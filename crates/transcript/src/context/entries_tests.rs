//! Tests for encoding Otto messages as Pi entries and for the stop-reason,
//! usage and tool-finish conversions.

use super::*;
use otto_core::model::{InputDelivery, InputProvenance, InputSource, InputTransport};

fn created_at() -> DateTime<Utc> {
    DateTime::from_timestamp_millis(1_788_000_000_123).expect("in range")
}

fn message(role: Role, blocks: Vec<Block>) -> Message {
    Message {
        role,
        blocks,
        created_at: created_at(),
        ..Message::default()
    }
}

fn encode(message: &Message) -> Result<(PiEntry, Message), PiError> {
    model_message_to_pi_entry(message, "e1", Some("p0"), &Header::default())
}

fn encode_err(message: &Message) -> PiError {
    encode(message).expect_err("message must be rejected")
}

fn tool_result_block() -> Block {
    Block {
        block_type: BlockType::ToolResult,
        text: "out".into(),
        tool_call_id: "call-1".into(),
        tool_name: "bash".into(),
        ..Block::default()
    }
}

fn tool_call_block() -> Block {
    Block {
        block_type: BlockType::ToolCall,
        tool_call_id: "call-1".into(),
        tool_name: "bash".into(),
        arguments: Some(RawValue::from_string("{}".into()).expect("raw")),
        ..Block::default()
    }
}

fn assistant(blocks: Vec<Block>, finish_reason: FinishReason) -> Message {
    Message {
        finish_reason: Some(finish_reason),
        ..message(Role::Assistant, blocks)
    }
}

fn provenance() -> InputProvenance {
    InputProvenance {
        source: InputSource::Tui,
        transport: InputTransport::Local,
        delivery: InputDelivery::Steering,
        client_source: None,
    }
}

fn wire(entry: &PiEntry) -> &PiMessage {
    entry.message.as_deref().expect("message payload")
}

#[test]
fn message_entry_records_the_creation_time_in_milliseconds() {
    let (entry, persisted) = encode(&message(Role::User, vec![Block::text("hi")])).expect("encode");
    assert_eq!(wire(&entry).timestamp, 1_788_000_000_123);
    assert_eq!(entry.timestamp, "2026-08-29T10:40:00.123Z");
    assert_eq!(entry.parent_id.as_deref(), Some("p0"));
    assert_eq!(persisted.id, "e1");
}

#[test]
fn user_message_rejects_each_assistant_only_field() {
    let finished = Message {
        finish_reason: Some(FinishReason::Stop),
        ..message(Role::User, vec![Block::text("hi")])
    };
    let with_usage = Message {
        usage: Some(Usage::default()),
        ..message(Role::User, vec![Block::text("hi")])
    };
    let expected = PiError::invalid("user message contains assistant-only metadata");
    assert_eq!(encode_err(&finished), expected);
    assert_eq!(encode_err(&with_usage), expected);
}

#[test]
fn tool_message_rejects_each_malformed_field() {
    let malformed = PiError::invalid("tool result message is malformed");
    let finished = Message {
        finish_reason: Some(FinishReason::Stop),
        ..message(Role::Tool, vec![tool_result_block()])
    };
    let with_usage = Message {
        usage: Some(Usage::default()),
        ..message(Role::Tool, vec![tool_result_block()])
    };
    let two_blocks = message(Role::Tool, vec![tool_result_block(), tool_result_block()]);
    assert_eq!(encode_err(&finished), malformed);
    assert_eq!(encode_err(&with_usage), malformed);
    // The block encoder rejects a second tool-result block before the
    // tool-message checks run.
    assert_eq!(
        encode_err(&two_blocks),
        PiError::invalid("tool-result block is incompatible with message role")
    );

    let required = PiError::invalid("tool result id and name are required");
    let mut blank_id = tool_result_block();
    blank_id.tool_call_id = " ".into();
    let mut blank_name = tool_result_block();
    blank_name.tool_name = " ".into();
    for block in [blank_id, blank_name] {
        assert_eq!(encode_err(&message(Role::Tool, vec![block])), required);
    }
    let (entry, _) = encode(&message(Role::Tool, vec![tool_result_block()])).expect("encode");
    assert_eq!(wire(&entry).role, "toolResult");
    assert_eq!(wire(&entry).tool_call_id, "call-1");
    assert_eq!(wire(&entry).is_error, Some(false));
}

#[test]
fn context_message_accepts_only_plain_text_blocks() {
    let expected = PiError::invalid("context message must contain only text blocks");
    let mut with_call_id = Block::text("a");
    with_call_id.tool_call_id = "call-1".into();
    let mut with_name = Block::text("a");
    with_name.tool_name = "bash".into();
    let mut with_arguments = Block::text("a");
    with_arguments.arguments = Some(RawValue::from_string("{}".into()).expect("raw"));
    let mut with_error = Block::text("a");
    with_error.is_error = true;
    for block in [
        with_call_id,
        with_name,
        with_arguments,
        with_error,
        Block::reasoning("a"),
    ] {
        let context = Message {
            context_type: "note".into(),
            ..message(Role::Context, vec![block])
        };
        assert_eq!(encode_err(&context), expected);
    }
}

#[test]
fn context_message_keeps_text_input_id_and_provenance() {
    let context = Message {
        context_type: "note".into(),
        input_id: "in-1".into(),
        input_provenance: Some(provenance()),
        ..message(Role::Context, vec![Block::text("a"), Block::text("b")])
    };
    let (entry, persisted) = encode(&context).expect("encode");
    let custom = entry.custom_message.as_deref().expect("custom message");
    assert_eq!(custom.content_text.as_deref(), Some("ab"));
    assert_eq!(
        custom.content.as_ref().map(|raw| raw.get()),
        Some(r#""ab""#)
    );
    let details = custom.details.as_ref().expect("details").get();
    assert!(details.contains(r#""inputId":"in-1""#), "{details}");
    assert!(details.contains(r#""inputProvenance""#), "{details}");

    assert_eq!(persisted.blocks, vec![Block::text("ab")]);
    assert_eq!(persisted.input_id, "in-1");
    assert_eq!(persisted.input_provenance, Some(provenance()));

    let decoded = pi_entry_to_context_messages(&entry).expect("decode");
    assert_eq!(decoded[0].input_id, "in-1");
    assert_eq!(decoded[0].input_provenance, Some(provenance()));
}

#[test]
fn only_assistant_messages_may_have_no_content() {
    assert_eq!(
        encode_err(&message(Role::User, Vec::new())),
        PiError::invalid("message content is required")
    );
    let (entry, _) = encode(&assistant(Vec::new(), FinishReason::Stop)).expect("encode");
    assert_eq!(
        wire(&entry).content.as_ref().map(|raw| raw.get()),
        Some("[]")
    );
}

#[test]
fn text_block_rejects_each_tool_field() {
    let expected = PiError::invalid("text block contains incompatible fields");
    let mut with_call_id = Block::text("a");
    with_call_id.tool_call_id = "call-1".into();
    let mut with_name = Block::text("a");
    with_name.tool_name = "bash".into();
    let mut with_arguments = Block::text("a");
    with_arguments.arguments = Some(RawValue::from_string("{}".into()).expect("raw"));
    let mut with_error = Block::text("a");
    with_error.is_error = true;
    for block in [with_call_id, with_name, with_arguments, with_error] {
        assert_eq!(encode_err(&message(Role::User, vec![block])), expected);
    }
}

#[test]
fn image_blocks_are_user_only_and_round_trip() {
    // The base64 data decodes to the 8-byte PNG signature.
    let image = Block::image("iVBORw0KGgo=", "image/png");
    let (entry, _) = encode(&message(Role::User, vec![image.clone()])).expect("encode");
    let content = wire(&entry).content.as_ref().expect("content").get();
    assert!(content.contains(r#""type":"image""#), "{content}");
    assert!(content.contains(r#""data":"iVBORw0KGgo=""#), "{content}");
    let decoded = pi_entry_to_context_messages(&entry).expect("decode");
    assert_eq!(decoded[0].blocks, vec![image.clone()]);

    assert_eq!(
        encode_err(&assistant(vec![image], FinishReason::Stop)),
        PiError::invalid("image content is incompatible with message role")
    );
}

#[test]
fn tool_call_block_requires_an_id_a_name_and_no_text_or_error() {
    let required = PiError::invalid("assistant tool-call id and name are required");
    let mut blank_id = tool_call_block();
    blank_id.tool_call_id = " ".into();
    let mut blank_name = tool_call_block();
    blank_name.tool_name = " ".into();
    for block in [blank_id, blank_name] {
        assert_eq!(
            encode_err(&assistant(vec![block], FinishReason::ToolCalls)),
            required
        );
    }

    let incompatible = PiError::invalid("tool-call block contains incompatible fields");
    let mut with_text = tool_call_block();
    with_text.text = "x".into();
    let mut with_error = tool_call_block();
    with_error.is_error = true;
    for block in [with_text, with_error] {
        assert_eq!(
            encode_err(&assistant(vec![block], FinishReason::ToolCalls)),
            incompatible
        );
    }
    encode(&assistant(vec![tool_call_block()], FinishReason::ToolCalls)).expect("valid call");
}

#[test]
fn tool_result_block_is_rejected_outside_a_tool_message() {
    assert_eq!(
        encode_err(&message(Role::User, vec![tool_result_block()])),
        PiError::invalid("tool-result block is incompatible with message role")
    );
}

#[test]
fn finish_reasons_map_to_pi_stop_reasons() {
    assert_eq!(
        model_finish_reason_to_pi(Some(FinishReason::Length)),
        Ok("length".into())
    );
    assert_eq!(
        model_finish_reason_to_pi(Some(FinishReason::Unknown)),
        Ok("error".into())
    );
    assert_eq!(
        model_finish_reason_to_pi(None),
        Err(PiError::invalid("unsupported assistant finish reason"))
    );

    let (entry, _) =
        encode(&assistant(vec![Block::text("a")], FinishReason::Length)).expect("encode");
    assert_eq!(wire(&entry).stop_reason, "length");
    assert_eq!(wire(&entry).error_message, "");
    let (entry, _) =
        encode(&assistant(vec![Block::text("a")], FinishReason::Unknown)).expect("encode");
    assert_eq!(wire(&entry).stop_reason, "error");
    assert_eq!(
        wire(&entry).error_message,
        "assistant response ended with an unknown finish reason"
    );

    assert_eq!(pi_stop_reason_to_model("length"), Ok(FinishReason::Length));
    assert_eq!(
        pi_stop_reason_to_model("aborted"),
        Ok(FinishReason::Unknown)
    );
}

#[test]
fn usage_total_may_reach_but_not_exceed_i64_max() {
    let at_limit = Usage {
        input_tokens: 1,
        output_tokens: i64::MAX - 1,
        ..Usage::default()
    };
    let encoded = model_usage_to_pi(Some(&at_limit))
        .expect("total equals i64::MAX")
        .expect("usage");
    assert_eq!(encoded.total_tokens, i64::MAX);
    assert_eq!(encoded.input, 1);

    let over = Usage {
        input_tokens: 2,
        output_tokens: i64::MAX - 1,
        ..Usage::default()
    };
    assert_eq!(
        model_usage_to_pi(Some(&over)),
        Err(PiError::invalid("usage token total overflows"))
    );
}

#[test]
fn pi_usage_rejects_each_negative_count() {
    let expected = PiError::invalid("assistant usage is outside the supported range");
    let base = PiUsage {
        input: 10,
        output: 1,
        total_tokens: 11,
        ..PiUsage::default()
    };
    let cases = [
        PiUsage {
            input: -1,
            ..base.clone()
        },
        PiUsage {
            output: -1,
            ..base.clone()
        },
        PiUsage {
            cache_read: -1,
            ..base.clone()
        },
        PiUsage {
            cache_write: -1,
            ..base.clone()
        },
        PiUsage {
            total_tokens: -1,
            ..base.clone()
        },
    ];
    for usage in cases {
        assert_eq!(
            pi_usage_to_model(Some(&usage)),
            Err(expected.clone()),
            "{usage:?}"
        );
    }
}

#[test]
fn pi_usage_cache_write_alone_marks_cache_writes_present() {
    let usage = PiUsage {
        input: 10,
        cache_write: 5,
        output: 1,
        total_tokens: 16,
        ..PiUsage::default()
    };
    assert_eq!(
        pi_usage_to_model(Some(&usage)),
        Ok(Some(Usage {
            input_tokens: 15,
            output_tokens: 1,
            cached_input_tokens: 0,
            cache_write_input_tokens: Some(5),
            cache_write_1h_input_tokens: None,
        }))
    );
}

#[test]
fn tool_calls_and_the_tool_calls_finish_reason_must_agree() {
    let call = vec![tool_call_block()];
    let text = vec![Block::text("a")];
    assert_eq!(
        validate_assistant_tool_finish(&call, Some(FinishReason::Stop)),
        Err(PiError::invalid(
            "assistant tool calls require tool_calls finish reason"
        ))
    );
    assert_eq!(
        validate_assistant_tool_finish(&text, Some(FinishReason::ToolCalls)),
        Err(PiError::invalid(
            "tool_calls finish reason requires a tool call"
        ))
    );
    assert_eq!(
        validate_assistant_tool_finish(&call, Some(FinishReason::ToolCalls)),
        Ok(())
    );
    assert_eq!(
        validate_assistant_tool_finish(&text, Some(FinishReason::Stop)),
        Ok(())
    );
}

#[test]
fn pi_usage_is_absent_only_when_every_count_is_zero() {
    assert_eq!(pi_usage_to_model(Some(&PiUsage::default())), Ok(None));
    let output_only = PiUsage {
        output: 5,
        total_tokens: 5,
        ..PiUsage::default()
    };
    assert_eq!(
        pi_usage_to_model(Some(&output_only)),
        Ok(Some(Usage {
            output_tokens: 5,
            ..Usage::default()
        }))
    );
    let input_only = PiUsage {
        input: 10,
        total_tokens: 10,
        ..PiUsage::default()
    };
    assert_eq!(
        pi_usage_to_model(Some(&input_only)),
        Ok(Some(Usage {
            input_tokens: 10,
            ..Usage::default()
        }))
    );
}

#[test]
fn pending_stop_reason_has_its_own_error() {
    assert_eq!(
        pi_stop_reason_to_model("pending"),
        Err(PiError::invalid(
            "pending assistant message cannot be persisted"
        ))
    );
    assert_eq!(
        pi_stop_reason_to_model("other"),
        Err(PiError::invalid("unsupported Pi assistant stop reason"))
    );
}

#[test]
fn user_input_id_alone_is_recorded_in_the_details() {
    let user = Message {
        input_id: "in-1".into(),
        ..message(Role::User, vec![Block::text("hi")])
    };
    let (entry, _) = encode(&user).expect("encode");
    let decoded = pi_entry_to_context_messages(&entry).expect("decode");
    assert_eq!(decoded[0].input_id, "in-1");
    assert_eq!(decoded[0].input_provenance, None);
}

#[test]
fn assistant_explicit_zero_usage_survives_a_round_trip() {
    let zero = Message {
        usage: Some(Usage::default()),
        ..assistant(vec![Block::text("a")], FinishReason::Stop)
    };
    let (entry, _) = encode(&zero).expect("encode");
    let decoded = pi_entry_to_context_messages(&entry).expect("decode");
    assert_eq!(decoded[0].usage, Some(Usage::default()));

    let (entry, _) =
        encode(&assistant(vec![Block::text("a")], FinishReason::Stop)).expect("encode");
    assert!(wire(&entry).details.is_none());
    let decoded = pi_entry_to_context_messages(&entry).expect("decode");
    assert_eq!(decoded[0].usage, None);
}

#[test]
fn tool_result_text_round_trips() {
    let (entry, _) = encode(&message(Role::Tool, vec![tool_result_block()])).expect("encode");
    let decoded = pi_entry_to_context_messages(&entry).expect("decode");
    assert_eq!(decoded[0].blocks, vec![tool_result_block()]);
}

#[test]
fn context_message_rejects_reserved_types() {
    for reserved in [COMPACTION_CONTEXT_TYPE, BRANCH_CONTEXT_TYPE] {
        let context = Message {
            context_type: reserved.into(),
            ..message(Role::Context, vec![Block::text("a")])
        };
        assert_eq!(
            encode_err(&context),
            PiError::invalid(format!("context type {reserved:?} is reserved"))
        );
    }
}

#[test]
fn context_entry_and_replayed_message_keep_every_field() {
    let usage = Usage {
        input_tokens: 4,
        output_tokens: 1,
        ..Usage::default()
    };
    let base = Message {
        id: "ignored".into(),
        context_type: "note".into(),
        display: true,
        ..message(Role::Context, vec![Block::text("body")])
    };
    let cases = [
        Message {
            context_metadata: Some(ContextMetadata {
                task_id: "t1".into(),
            }),
            ..base.clone()
        },
        Message {
            input_id: "in-1".into(),
            ..base.clone()
        },
        Message {
            usage: Some(usage),
            ..base.clone()
        },
        Message {
            input_provenance: Some(provenance()),
            ..base.clone()
        },
    ];
    for context in cases {
        let (entry, persisted) = encode(&context).expect("encode");
        assert_eq!(entry.id, "e1");
        assert_eq!(entry.parent_id.as_deref(), Some("p0"));
        let custom = entry.custom_message.as_deref().expect("custom message");
        assert_eq!(custom.custom_type, "note");
        assert!(custom.display);
        assert!(custom.details.is_some(), "{context:?}");
        let expected = Message {
            id: "e1".into(),
            ..context.clone()
        };
        assert_eq!(persisted, expected);
        let mut decoded = pi_entry_to_context_messages(&entry).expect("decode");
        let decoded = decoded.remove(0);
        assert_eq!(decoded.context_metadata, context.context_metadata);
        assert_eq!(decoded.input_id, context.input_id);
        assert_eq!(decoded.usage, context.usage);
        assert_eq!(decoded.input_provenance, context.input_provenance);
    }
}
