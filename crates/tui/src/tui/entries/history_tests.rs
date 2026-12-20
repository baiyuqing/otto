//! Entry identity, block classification and operation coalescing of
//! `entries_from_history`, and live tool frames folded by `reduce_tool_event_at`.
use super::*;
use otto_events::{WireEvent, WireToolResult};
use serde_json::value::RawValue;

fn message(role: Role, blocks: Vec<Block>) -> Message {
    Message {
        role,
        blocks,
        ..Message::default()
    }
}

fn raw(json: &str) -> Option<Box<RawValue>> {
    Some(RawValue::from_string(json.into()).expect("raw json"))
}

fn ids(entries: &[Entry]) -> Vec<&str> {
    entries.iter().map(|entry| entry.id.as_str()).collect()
}

fn tool_entry(id: &str) -> Entry {
    Entry {
        id: id.into(),
        kind: Some(EntryKind::Tool),
        ..Entry::default()
    }
}

/// Without a message id, the id is `message-<index>-<entry kind label>`; with
/// one it is `message-<index>-<message id>`. Each text run within a message
/// takes the next ordinal.
#[test]
fn entry_ids_use_the_message_id_or_the_entry_kind_label_and_count_text_runs() {
    let context = Message {
        display: true,
        context_type: "other".into(),
        ..message(Role::Context, vec![Block::text("ctx")])
    };
    let orphan = Block {
        block_type: BlockType::ToolResult,
        tool_call_id: "c9".into(),
        text: "late".into(),
        ..Block::default()
    };
    let history = [
        message(Role::User, vec![Block::text("u")]),
        message(
            Role::Assistant,
            vec![Block::text("a"), Block::reasoning("r"), Block::text("b")],
        ),
        Message {
            id: "m2".into(),
            ..message(Role::Assistant, vec![Block::text("c")])
        },
        message(Role::Other("error".into()), vec![Block::text("boom")]),
        message(Role::Other("custom".into()), vec![Block::text("note")]),
        context,
        message(Role::Tool, Vec::new()),
        message(Role::Tool, vec![orphan]),
    ];
    let (entries, _) = entries_from_history(&history);
    assert_eq!(
        ids(&entries),
        [
            "message-0-user-text-0",
            "message-1-assistant-text-0",
            "message-1-assistant-reasoning-1",
            "message-1-assistant-text-1",
            "message-2-m2-text-0",
            "message-3-error-text-0",
            "message-4-system-text-0",
            "message-5-system-text-0",
            "message-6-tool-text-0",
            "message-7-tool-tool-0",
        ]
    );
    let kinds: Vec<_> = entries.iter().map(|entry| entry.kind).collect();
    assert_eq!(
        kinds,
        [
            Some(EntryKind::User),
            Some(EntryKind::Assistant),
            Some(EntryKind::Reasoning),
            Some(EntryKind::Assistant),
            Some(EntryKind::Assistant),
            Some(EntryKind::Error),
            Some(EntryKind::System),
            Some(EntryKind::System),
            Some(EntryKind::Tool),
            Some(EntryKind::Tool),
        ]
    );
    let raws: Vec<_> = entries.iter().map(|entry| entry.raw.as_str()).collect();
    assert_eq!(
        raws,
        ["u", "a", "r", "b", "c", "boom", "note", "ctx", "", ""]
    );
}

/// Only a displayed context message of type `task_notification` is a task
/// notification; any other role or context type is an ordinary message.
#[test]
fn only_a_context_task_notification_becomes_a_notification_entry() {
    let history = [
        Message {
            context_type: "task_notification".into(),
            ..message(Role::User, vec![Block::text("user words")])
        },
        Message {
            display: true,
            context_type: "other".into(),
            ..message(Role::Context, vec![Block::text("context words")])
        },
        Message {
            display: true,
            context_type: "task_notification".into(),
            ..message(Role::Context, vec![Block::text("[task-notification] done")])
        },
    ];
    let (entries, _) = entries_from_history(&history);
    assert_eq!(
        ids(&entries),
        [
            "message-0-user-text-0",
            "message-1-system-text-0",
            "message-2-system"
        ]
    );
    assert_eq!(entries[0].kind, Some(EntryKind::User));
    assert_eq!(entries[1].raw, "context words");
    assert_eq!(entries[2].kind, Some(EntryKind::System));
    assert_eq!(entries[2].raw, "[task-notification] done");
}

/// An image belongs to its user message for rewind and recall anchoring; an
/// image in any other message has no user message id.
#[test]
fn an_image_carries_the_user_message_id_only_in_a_user_message() {
    let image = || Block::image("iVBORw0KGgo=", "image/png");
    let history = [
        Message {
            id: "u1".into(),
            ..message(Role::User, vec![image()])
        },
        Message {
            id: "a1".into(),
            ..message(Role::Assistant, vec![image()])
        },
    ];
    let (entries, _) = entries_from_history(&history);
    assert_eq!(entries.len(), 2);
    assert_eq!(
        entries[0],
        Entry {
            id: "message-0-u1-image-0".into(),
            kind: Some(EntryKind::User),
            raw: "[image]".into(),
            user_message_id: "u1".into(),
            ..Entry::default()
        }
    );
    // The entry kind of an image outside a user message is not documented, so
    // only its identity fields are checked.
    assert_eq!(entries[1].id, "message-1-a1-image-0");
    assert_eq!(entries[1].raw, "[image]");
    assert_eq!(entries[1].user_message_id, "");
}

#[test]
fn an_unanswered_tool_call_keeps_its_name_arguments_and_attempt() {
    let history = [message(
        Role::Assistant,
        vec![Block {
            block_type: BlockType::ToolCall,
            tool_call_id: "c1".into(),
            tool_name: "bash".into(),
            arguments: raw(r#"{"command":"ls"}"#),
            invocation_attempt: Some(2),
            ..Block::default()
        }],
    )];
    let (entries, _) = entries_from_history(&history);
    assert_eq!(
        entries,
        [Entry {
            tool_call_id: "c1".into(),
            tool_name: "bash".into(),
            tool_args: r#"{"command":"ls"}"#.into(),
            tool_attempt: 2,
            ..tool_entry("message-0-assistant-tool-0")
        }]
    );
}

#[test]
fn an_unpaired_tool_result_keeps_every_block_field() {
    let history = [message(
        Role::Tool,
        vec![Block {
            block_type: BlockType::ToolResult,
            tool_call_id: "c9".into(),
            tool_name: "read".into(),
            arguments: raw(r#"{"path":"a.txt"}"#),
            text: "contents".into(),
            is_error: true,
            invocation_attempt: Some(3),
            ..Block::default()
        }],
    )];
    let (entries, _) = entries_from_history(&history);
    assert_eq!(
        entries,
        [Entry {
            tool_call_id: "c9".into(),
            tool_name: "read".into(),
            tool_args: r#"{"path":"a.txt"}"#.into(),
            tool_output: "contents".into(),
            tool_error: true,
            tool_done: true,
            tool_attempt: 3,
            ..tool_entry("message-0-tool-tool-0")
        }]
    );
}

/// An unknown block is a tool row when it is in a tool message or carries any
/// tool field (call id, name, arguments, error flag); otherwise its text joins
/// the message text. A tool row is done when it has text or is an error.
#[test]
fn an_unknown_block_is_a_tool_row_only_with_tool_role_or_tool_fields() {
    let other = |text: &str, change: fn(&mut Block)| {
        let mut block = Block {
            block_type: BlockType::Other("custom_block".into()),
            text: text.into(),
            ..Block::default()
        };
        change(&mut block);
        block
    };
    let reduce = |role: Role, block: Block| entries_from_history(&[message(role, vec![block])]).0;
    let assistant_tool = "message-0-assistant-tool-0";

    assert_eq!(
        reduce(Role::Assistant, other("payload", |_| {})),
        [Entry {
            raw: "payload".into(),
            ..Entry::new("message-0-assistant-text-0".into(), EntryKind::Assistant)
        }]
    );
    assert_eq!(
        reduce(Role::Tool, other("payload", |_| {})),
        [Entry {
            tool_output: "payload".into(),
            tool_done: true,
            ..tool_entry("message-0-tool-tool-0")
        }]
    );
    assert_eq!(
        reduce(
            Role::Assistant,
            other("payload", |block| block.tool_call_id = "c1".into())
        ),
        [Entry {
            tool_call_id: "c1".into(),
            tool_output: "payload".into(),
            tool_done: true,
            ..tool_entry(assistant_tool)
        }]
    );
    assert_eq!(
        reduce(
            Role::Assistant,
            other("payload", |block| block.tool_name = "fetch".into())
        ),
        [Entry {
            tool_name: "fetch".into(),
            tool_output: "payload".into(),
            tool_done: true,
            ..tool_entry(assistant_tool)
        }]
    );
    assert_eq!(
        reduce(
            Role::Assistant,
            other("payload", |block| block.arguments = raw(r#"{"k":1}"#))
        ),
        [Entry {
            tool_args: r#"{"k":1}"#.into(),
            tool_output: "payload".into(),
            tool_done: true,
            ..tool_entry(assistant_tool)
        }]
    );
    assert_eq!(
        reduce(
            Role::Assistant,
            other("payload", |block| block.is_error = true)
        ),
        [Entry {
            tool_output: "payload".into(),
            tool_error: true,
            tool_done: true,
            ..tool_entry(assistant_tool)
        }]
    );
    assert_eq!(
        reduce(
            Role::Assistant,
            other("", |block| block.tool_call_id = "c2".into())
        ),
        [Entry {
            tool_call_id: "c2".into(),
            ..tool_entry(assistant_tool)
        }]
    );
    assert_eq!(
        reduce(Role::Assistant, other("", |block| block.is_error = true)),
        [Entry {
            tool_error: true,
            tool_done: true,
            ..tool_entry(assistant_tool)
        }]
    );
}

/// Calls with the same operation id are one logical invocation (the later
/// attempt replaces the earlier); calls with different operation ids stay apart.
#[test]
fn history_coalesces_calls_by_operation_id_only() {
    let call = |id: &str, name: &str, operation: &str, attempt: u32| {
        message(
            Role::Assistant,
            vec![Block {
                block_type: BlockType::ToolCall,
                tool_call_id: id.into(),
                tool_name: name.into(),
                invocation_id: operation.into(),
                invocation_attempt: Some(attempt),
                ..Block::default()
            }],
        )
    };
    let history = [
        call("c1", "bash", "op_a", 1),
        call("c1", "bash", "op_a", 2),
        call("c2", "read", "op_b", 1),
    ];
    let (entries, _) = entries_from_history(&history);
    assert_eq!(
        entries,
        [
            Entry {
                tool_call_id: "c1".into(),
                tool_name: "bash".into(),
                tool_attempt: 2,
                operation_id: Some("op_a".into()),
                ..tool_entry("operation:op_a")
            },
            Entry {
                tool_call_id: "c2".into(),
                tool_name: "read".into(),
                tool_attempt: 1,
                operation_id: Some("op_b".into()),
                ..tool_entry("operation:op_b")
            },
        ]
    );
}

fn finished(operation: &str, attempt: u32, content: &str) -> WireEvent {
    WireEvent {
        event_type: "tool_call_finished".into(),
        operation_id: operation.into(),
        tool_call_id: "call-f".into(),
        tool_name: "grep".into(),
        attempt: Some(attempt),
        result: Some(WireToolResult {
            content: content.into(),
            ..WireToolResult::default()
        }),
        ..WireEvent::default()
    }
}

fn started(operation: &str, attempt: u32, args: &str, name: &str) -> WireEvent {
    WireEvent {
        event_type: "tool_call_started".into(),
        operation_id: operation.into(),
        tool_call_id: format!("call-{name}"),
        tool_name: name.into(),
        attempt: Some(attempt),
        tool_args: otto_events::tool_args_raw(args),
        ..WireEvent::default()
    }
}

/// An attach stream can deliver a finish whose start was never seen; the row
/// still shows the frame's tool identity and result.
#[test]
fn a_finish_without_a_start_creates_a_completed_row_with_the_frame_identity() {
    let mut entries = Vec::new();
    reduce_tool_event_at(
        &mut entries,
        &finished("op_f", 1, "3 matches"),
        Some(Instant::now()),
    );
    assert_eq!(
        entries,
        [Entry {
            tool_call_id: "call-f".into(),
            tool_name: "grep".into(),
            operation_id: Some("op_f".into()),
            tool_attempt: 1,
            tool_output: "3 matches".into(),
            tool_done: true,
            ..tool_entry("operation:op_f")
        }]
    );
}

#[test]
fn a_replayed_start_of_a_finished_attempt_keeps_the_recorded_call() {
    let mut entries = Vec::new();
    let now = Some(Instant::now());
    reduce_tool_event_at(&mut entries, &started("op_r", 1, r#"{"a":1}"#, "bash"), now);
    reduce_tool_event_at(&mut entries, &finished("op_r", 1, "ok"), now);
    reduce_tool_event_at(
        &mut entries,
        &started("op_r", 1, r#"{"a":2}"#, "other"),
        now,
    );
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].tool_args, r#"{"a":1}"#);
    assert_eq!(entries[0].tool_name, "bash");
    assert_eq!(entries[0].tool_call_id, "call-bash");
    assert!(entries[0].tool_done);
    assert_eq!(entries[0].tool_output, "ok");
}

/// A row completed in stored history (attempt 0, no live attempt seen) is final:
/// replayed live frames neither restart it nor replace its result.
#[test]
fn live_frames_do_not_reopen_or_overwrite_a_completed_history_row() {
    let history = [
        message(
            Role::Assistant,
            vec![Block {
                block_type: BlockType::ToolCall,
                tool_call_id: "c1".into(),
                tool_name: "bash".into(),
                invocation_id: "op_h".into(),
                ..Block::default()
            }],
        ),
        message(
            Role::Tool,
            vec![Block {
                block_type: BlockType::ToolResult,
                tool_call_id: "c1".into(),
                text: "from history".into(),
                ..Block::default()
            }],
        ),
    ];
    let (mut entries, _) = entries_from_history(&history);
    let recorded = entries.clone();
    assert_eq!(recorded[0].tool_attempt, 0);
    assert!(recorded[0].tool_done);
    let now = Some(Instant::now());
    reduce_tool_event_at(&mut entries, &started("op_h", 1, "{}", "bash"), now);
    assert_eq!(
        entries, recorded,
        "a replayed start must not reopen the row"
    );
    reduce_tool_event_at(&mut entries, &finished("op_h", 1, "live"), now);
    assert_eq!(entries, recorded, "a replayed finish must not replace it");
}

/// A finish for a newer attempt whose start was not observed records the new
/// result and has no execution time: the previous attempt's clock does not apply.
#[test]
fn a_finish_for_an_unstarted_newer_attempt_replaces_the_result_and_clears_the_time() {
    let start = Instant::now();
    let mut entries = Vec::new();
    reduce_tool_event_at(&mut entries, &started("op_n", 1, "{}", "grep"), Some(start));
    reduce_tool_event_at(
        &mut entries,
        &finished("op_n", 1, "first"),
        Some(start + Duration::from_secs(3)),
    );
    assert_eq!(entries[0].tool_elapsed, Some(Duration::from_secs(3)));
    reduce_tool_event_at(
        &mut entries,
        &finished("op_n", 2, "second"),
        Some(start + Duration::from_secs(5)),
    );
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].tool_attempt, 2);
    assert_eq!(entries[0].tool_output, "second");
    assert_eq!(entries[0].tool_started, None);
    assert_eq!(entries[0].tool_elapsed, None);
    assert_eq!(
        entries[0].execution_elapsed(start + Duration::from_secs(9)),
        None
    );
}
