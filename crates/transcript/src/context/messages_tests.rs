//! Tests for decoding Pi entries into context messages and for warning-type
//! sanitizing.

use super::*;

fn message_entry(message: PiMessage) -> PiEntry {
    let mut entry = PiEntry::new("message", "e1", None, "2026-08-27T12:00:00Z");
    entry.message = Some(Box::new(message));
    entry
}

fn decode_one(message: PiMessage) -> Result<Message, PiError> {
    let mut messages = pi_entry_to_context_messages(&message_entry(message))?;
    assert_eq!(messages.len(), 1);
    Ok(messages.remove(0))
}

fn tool_result(tool_call_id: &str, tool_name: &str, is_error: Option<bool>) -> PiMessage {
    PiMessage {
        role: "toolResult".into(),
        content_text: Some("out".into()),
        tool_call_id: tool_call_id.into(),
        tool_name: tool_name.into(),
        is_error,
        ..PiMessage::default()
    }
}

fn assistant_with(block: PiContentBlock) -> PiMessage {
    PiMessage {
        role: "assistant".into(),
        content_blocks: vec![block],
        stop_reason: "toolUse".into(),
        usage: Some(PiUsage::default()),
        ..PiMessage::default()
    }
}

fn tool_call(name: &str, arguments: &str) -> PiContentBlock {
    PiContentBlock {
        type_name: "toolCall".into(),
        id: "call-1".into(),
        name: name.into(),
        arguments: Some(RawValue::from_string(arguments.into()).expect("raw")),
        ..PiContentBlock::default()
    }
}

#[test]
fn branch_summary_message_role_becomes_a_branch_summary_context_message() {
    let decoded = decode_one(PiMessage {
        role: "branchSummary".into(),
        summary: "left the main path".into(),
        ..PiMessage::default()
    })
    .expect("decode");
    assert_eq!(decoded.role, Role::Context);
    assert_eq!(decoded.context_type, BRANCH_CONTEXT_TYPE);
    assert!(decoded.display);
    assert_eq!(decoded.id, "e1");
    assert_eq!(decoded.text(), "[Branch summary]\nleft the main path");
}

#[test]
fn tool_result_message_requires_id_name_and_error_flag() {
    let expected = PiError::invalid("tool-result message is malformed");
    for wire in [
        tool_result(" ", "bash", Some(false)),
        tool_result("call-1", " ", Some(false)),
        tool_result("call-1", "bash", None),
    ] {
        assert_eq!(decode_one(wire), Err(expected.clone()));
    }
    let decoded = decode_one(tool_result("call-1", "bash", Some(true))).expect("decode");
    assert_eq!(decoded.role, Role::Tool);
    assert_eq!(
        decoded.blocks,
        vec![Block {
            block_type: BlockType::ToolResult,
            text: "out".into(),
            tool_call_id: "call-1".into(),
            tool_name: "bash".into(),
            is_error: true,
            ..Block::default()
        }]
    );
}

#[test]
fn tool_call_content_requires_a_name_and_object_arguments() {
    let expected = PiError::new(
        PiErrorKind::UnsupportedContent,
        "tool-call shape cannot be represented",
    );
    for block in [tool_call(" ", "{}"), tool_call("bash", "[1]")] {
        assert_eq!(decode_one(assistant_with(block)), Err(expected.clone()));
    }
    let decoded = decode_one(assistant_with(tool_call("bash", r#"{"a":1}"#))).expect("decode");
    assert_eq!(decoded.finish_reason, Some(FinishReason::ToolCalls));
    assert_eq!(
        decoded.blocks,
        vec![Block {
            block_type: BlockType::ToolCall,
            tool_call_id: "call-1".into(),
            tool_name: "bash".into(),
            arguments: Some(RawValue::from_string(r#"{"a":1}"#.into()).expect("raw")),
            ..Block::default()
        }]
    );
}

#[test]
fn custom_message_content_blocks_must_be_unsigned_text() {
    let expected = PiError::new(
        PiErrorKind::UnsupportedContent,
        "context content must be plain text",
    );
    let image = PiContentBlock {
        type_name: "image".into(),
        data: "iVBORw0KGgo=".into(),
        mime_type: "image/png".into(),
        ..PiContentBlock::default()
    };
    let signed = PiContentBlock {
        type_name: "text".into(),
        text: "a".into(),
        text_signature: "sig".into(),
        ..PiContentBlock::default()
    };
    let plain = |text: &str| PiContentBlock {
        type_name: "text".into(),
        text: text.into(),
        ..PiContentBlock::default()
    };
    let custom_entry = |blocks: Vec<PiContentBlock>| {
        let mut entry = PiEntry::new("custom_message", "e1", None, "2026-08-27T12:00:00Z");
        entry.custom_message = Some(Box::new(PiCustomMessage {
            custom_type: TASK_NOTIFICATION_CONTEXT_TYPE.into(),
            content_blocks: blocks,
            ..PiCustomMessage::default()
        }));
        entry
    };
    for block in [image, signed] {
        assert_eq!(
            pi_entry_to_context_messages(&custom_entry(vec![block])),
            Err(expected.clone())
        );
    }
    let decoded =
        pi_entry_to_context_messages(&custom_entry(vec![plain("a"), plain("b")])).expect("decode");
    assert_eq!(decoded[0].text(), "ab");
}

#[test]
fn warning_type_keeps_safe_ascii_and_truncates_to_32_bytes() {
    assert_eq!(sanitize_warning_type("otto.task_v-2"), "otto.task_v-2");
    assert_eq!(sanitize_warning_type("a b/é"), "a?b??");
    assert_eq!(sanitize_warning_type(""), "unknown");
    assert_eq!(sanitize_warning_type(&"x".repeat(40)), "x".repeat(32));
}

fn entry_time() -> DateTime<Utc> {
    parse_rfc3339("2026-08-27T12:00:00Z").expect("valid timestamp")
}

#[test]
fn decoded_messages_take_the_entry_id_and_timestamp() {
    let decoded = decode_one(PiMessage {
        role: "user".into(),
        content_text: Some("hi".into()),
        ..PiMessage::default()
    })
    .expect("decode");
    assert_eq!(decoded.id, "e1");
    assert_eq!(decoded.created_at, entry_time());
    assert_eq!(decoded.blocks, vec![Block::text("hi")]);
}

#[test]
fn branch_summary_entry_keeps_its_time_and_usage() {
    let mut entry = PiEntry::new("branch_summary", "b1", None, "2026-08-27T12:00:00Z");
    entry.branch_summary = Some(Box::new(crate::pi::PiBranchSummary {
        summary: "s".into(),
        usage: Some(PiUsage {
            input: 10,
            output: 1,
            total_tokens: 11,
            ..PiUsage::default()
        }),
        ..Default::default()
    }));
    let decoded = pi_entry_to_context_messages(&entry).expect("decode");
    assert_eq!(decoded[0].created_at, entry_time());
    assert_eq!(
        decoded[0].usage,
        Some(Usage {
            input_tokens: 10,
            output_tokens: 1,
            ..Usage::default()
        })
    );
    assert_eq!(decoded[0].text(), "[Branch summary]\ns");
}

fn custom_text_entry(custom_type: &str, details: Option<&str>) -> PiEntry {
    let mut entry = PiEntry::new("custom_message", "e1", None, "2026-08-27T12:00:00Z");
    entry.custom_message = Some(Box::new(PiCustomMessage {
        custom_type: custom_type.into(),
        content_text: Some("body".into()),
        details: details.map(|raw| RawValue::from_string(raw.into()).expect("raw")),
        ..PiCustomMessage::default()
    }));
    entry
}

// Otto's own notification types round-trip undecorated; other writers'
// custom types get the "[Custom context: ...]" prefix.
#[test]
fn only_foreign_custom_types_are_decorated() {
    for custom_type in [
        TASK_NOTIFICATION_CONTEXT_TYPE,
        PARENT_MESSAGE_CONTEXT_TYPE,
        CAPABILITY_UPDATE_CONTEXT_TYPE,
    ] {
        let decoded =
            pi_entry_to_context_messages(&custom_text_entry(custom_type, None)).expect("decode");
        assert_eq!(decoded[0].text(), "body", "{custom_type}");
    }
    let decoded = pi_entry_to_context_messages(&custom_text_entry("note", None)).expect("decode");
    assert_eq!(decoded[0].text(), "[Custom context: note]\nbody");
}

#[test]
fn custom_message_task_id_becomes_context_metadata_only_when_present() {
    let with_task = custom_text_entry("note", Some(r#"{"otto":{"taskId":"t1"}}"#));
    let decoded = pi_entry_to_context_messages(&with_task).expect("decode");
    assert_eq!(
        decoded[0].context_metadata,
        Some(ContextMetadata {
            task_id: "t1".into()
        })
    );
    let without_task = custom_text_entry("note", Some(r#"{"otto":{"inputId":"in-1"}}"#));
    let decoded = pi_entry_to_context_messages(&without_task).expect("decode");
    assert_eq!(decoded[0].context_metadata, None);
    assert_eq!(decoded[0].input_id, "in-1");
}
