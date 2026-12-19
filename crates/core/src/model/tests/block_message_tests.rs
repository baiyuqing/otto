//! Wire-value decoding, `Block` and `ToolDefinition` equality, per-field
//! validation of blocks, messages and usage, input ids, and image limits.

use super::*;

const PNG_SIGNATURE: &[u8] = b"\x89PNG\r\n\x1a\n";

fn tool_result() -> Block {
    Block {
        block_type: BlockType::ToolResult,
        tool_call_id: "call-1".into(),
        tool_name: "read".into(),
        text: "output".into(),
        ..Block::default()
    }
}

fn png_image() -> Block {
    Block::image(BASE64.encode(PNG_SIGNATURE), "image/png")
}

fn image_of(bytes: &[u8], mime_type: &str) -> Block {
    Block::image(BASE64.encode(bytes), mime_type)
}

#[test]
fn wire_strings_decode_into_known_variants() {
    for (wire, role) in [
        ("user", Role::User),
        ("assistant", Role::Assistant),
        ("tool", Role::Tool),
        ("context", Role::Context),
        ("system", Role::Other("system".into())),
    ] {
        assert_eq!(Role::from(wire.to_owned()), role, "role {wire}");
    }
    for (wire, block_type) in [
        ("text", BlockType::Text),
        ("image", BlockType::Image),
        ("tool_call", BlockType::ToolCall),
        ("tool_result", BlockType::ToolResult),
        ("reasoning", BlockType::Reasoning),
        ("audio", BlockType::Other("audio".into())),
    ] {
        assert_eq!(BlockType::from(wire.to_owned()), block_type, "block {wire}");
    }
    for (wire, reason) in [
        ("stop", FinishReason::Stop),
        ("tool_calls", FinishReason::ToolCalls),
        ("length", FinishReason::Length),
        ("unknown", FinishReason::Unknown),
        ("refusal", FinishReason::Other("refusal".into())),
    ] {
        assert_eq!(FinishReason::from(wire.to_owned()), reason, "reason {wire}");
    }
    let message: Message = serde_json::from_str(
        r#"{"id":"m1","role":"assistant","blocks":[{"type":"text","text":"x"}],"finish_reason":"length"}"#,
    )
    .expect("decode");
    assert_eq!(message.finish_reason, Some(FinishReason::Length));
    assert_eq!(message.validate(), Ok(()));
}

#[test]
fn block_debug_reports_data_length_not_data() {
    let block = png_image();
    assert_eq!(
        format!("{block:?}"),
        "Block { block_type: Image, text: \"\", data_bytes: 12, mime_type: \"image/png\", \
         tool_call_id: \"\", tool_name: \"\", invocation_id: \"\", invocation_attempt: None, \
         arguments: None, is_error: false, operation_metadata: None }"
    );
}

#[test]
fn partial_operation_metadata_is_rejected_on_decode() {
    for json in [
        r#"{"type":"tool_result","tool_call_id":"c1","tool_name":"read","stop_reason":"process_lost"}"#,
        r#"{"type":"tool_result","tool_call_id":"c1","tool_name":"read","effect_certainty":"unknown"}"#,
        r#"{"type":"tool_result","tool_call_id":"c1","tool_name":"read","operation_id":"op-1"}"#,
    ] {
        let error = serde_json::from_str::<Block>(json).expect_err(json);
        assert!(
            error
                .to_string()
                .contains("operation disposition is required"),
            "{json}: {error}"
        );
    }
}

#[test]
fn block_equality_compares_every_field() {
    assert_eq!(Block::text("a"), Block::text("a"));
    assert_ne!(Block::text("a"), Block::text("b"));
    assert_ne!(Block::text("a"), Block::reasoning("a"));
    let with_attempt = Block {
        invocation_attempt: Some(1),
        ..tool_result()
    };
    assert_ne!(with_attempt, tool_result());
}

#[test]
fn text_block_rejects_each_incompatible_field() {
    let cases = [
        Block {
            data: "AA==".into(),
            ..Block::text("x")
        },
        Block {
            mime_type: "image/png".into(),
            ..Block::text("x")
        },
        Block {
            tool_call_id: "c1".into(),
            ..Block::text("x")
        },
        Block {
            tool_name: "read".into(),
            ..Block::text("x")
        },
        Block {
            arguments: raw("{}"),
            ..Block::text("x")
        },
        Block {
            is_error: true,
            ..Block::text("x")
        },
    ];
    for (index, block) in cases.iter().enumerate() {
        assert_eq!(
            block.validate(),
            Err(ValidationError("text block contains incompatible fields")),
            "case {index}"
        );
    }
}

#[test]
fn image_block_rejects_each_incompatible_field() {
    assert_eq!(png_image().validate(), Ok(()));
    let cases = [
        Block {
            text: "x".into(),
            ..png_image()
        },
        Block {
            tool_call_id: "c1".into(),
            ..png_image()
        },
        Block {
            tool_name: "read".into(),
            ..png_image()
        },
        Block {
            arguments: raw("{}"),
            ..png_image()
        },
        Block {
            is_error: true,
            ..png_image()
        },
        Block {
            operation_metadata: Some(operation_metadata()),
            ..png_image()
        },
        Block {
            mime_type: "image/gif".into(),
            ..png_image()
        },
    ];
    for (index, block) in cases.iter().enumerate() {
        assert_eq!(
            block.validate(),
            Err(ValidationError("image block is malformed")),
            "case {index}"
        );
    }
}

#[test]
fn tool_call_block_rejects_each_incompatible_field() {
    let valid = || tool_call("c1", "read", r#"{"path":"a"}"#);
    assert_eq!(valid().validate(), Ok(()));
    let cases = [
        tool_call("c1", " ", "{}"),
        Block {
            text: "x".into(),
            ..valid()
        },
        Block {
            data: "AA==".into(),
            ..valid()
        },
        Block {
            mime_type: "image/png".into(),
            ..valid()
        },
        Block {
            is_error: true,
            ..valid()
        },
        Block {
            operation_metadata: Some(operation_metadata()),
            ..valid()
        },
        Block {
            arguments: None,
            ..valid()
        },
        tool_call("c1", "read", "[1]"),
    ];
    for (index, block) in cases.iter().enumerate() {
        assert_eq!(
            block.validate(),
            Err(ValidationError("tool-call block is malformed")),
            "case {index}"
        );
    }
}

#[test]
fn tool_result_block_rejects_each_incompatible_field() {
    assert_eq!(tool_result().validate(), Ok(()));
    let cases = [
        Block {
            tool_name: " ".into(),
            ..tool_result()
        },
        Block {
            data: "AA==".into(),
            ..tool_result()
        },
        Block {
            mime_type: "image/png".into(),
            ..tool_result()
        },
        Block {
            arguments: raw("{}"),
            ..tool_result()
        },
    ];
    for (index, block) in cases.iter().enumerate() {
        assert_eq!(
            block.validate(),
            Err(ValidationError("tool-result block is malformed")),
            "case {index}"
        );
    }
}

#[test]
fn reasoning_block_rejects_each_incompatible_field() {
    assert_eq!(Block::reasoning("plan").validate(), Ok(()));
    let cases = [
        Block::reasoning(""),
        Block {
            data: "AA==".into(),
            ..Block::reasoning("plan")
        },
        Block {
            mime_type: "image/png".into(),
            ..Block::reasoning("plan")
        },
        Block {
            tool_call_id: "c1".into(),
            ..Block::reasoning("plan")
        },
        Block {
            tool_name: "read".into(),
            ..Block::reasoning("plan")
        },
        Block {
            arguments: raw("{}"),
            ..Block::reasoning("plan")
        },
        Block {
            is_error: true,
            ..Block::reasoning("plan")
        },
        Block {
            operation_metadata: Some(operation_metadata()),
            ..Block::reasoning("plan")
        },
    ];
    for (index, block) in cases.iter().enumerate() {
        assert_eq!(
            block.validate(),
            Err(ValidationError("reasoning block is malformed")),
            "case {index}"
        );
    }
}

#[test]
fn tool_definition_equality_compares_name_description_and_parameters() {
    let definition = || ToolDefinition {
        name: "read".into(),
        description: "Read a file".into(),
        parameters: raw(r#"{"type":"object"}"#),
    };
    assert_eq!(definition(), definition());
    assert_ne!(
        ToolDefinition {
            name: "write".into(),
            ..definition()
        },
        definition()
    );
    assert_ne!(
        ToolDefinition {
            description: "Write a file".into(),
            ..definition()
        },
        definition()
    );
    assert_ne!(
        ToolDefinition {
            parameters: raw(r#"{"type":"string"}"#),
            ..definition()
        },
        definition()
    );
    assert_ne!(
        ToolDefinition {
            parameters: None,
            ..definition()
        },
        definition()
    );
}

#[test]
fn usage_cache_write_bounds_are_inclusive() {
    let base = Usage {
        input_tokens: 100,
        output_tokens: 4,
        cached_input_tokens: 60,
        ..Default::default()
    };
    let accepted = [
        (Some(0), None),
        (Some(40), None),
        (Some(40), Some(0)),
        (Some(40), Some(40)),
    ];
    for (written, one_hour) in accepted {
        let usage = Usage {
            cache_write_input_tokens: written,
            cache_write_1h_input_tokens: one_hour,
            ..base
        };
        assert_eq!(usage.validate(), Ok(()), "{written:?} {one_hour:?}");
    }
    assert_eq!(
        Usage {
            cache_write_input_tokens: Some(-1),
            ..base
        }
        .validate(),
        Err(ValidationError(
            "cache writes must fit within uncached input tokens"
        ))
    );
    assert_eq!(
        Usage {
            cache_write_input_tokens: Some(41),
            ..base
        }
        .validate(),
        Err(ValidationError(
            "cache writes must fit within uncached input tokens"
        ))
    );
    assert_eq!(
        Usage {
            cache_write_input_tokens: Some(40),
            cache_write_1h_input_tokens: Some(-1),
            ..base
        }
        .validate(),
        Err(ValidationError(
            "one-hour cache writes must fit within cache writes"
        ))
    );
}

#[test]
fn false_and_zero_fields_are_omitted_from_json() {
    assert_eq!(
        serde_json::to_string(&Block::text("x")).expect("encode"),
        r#"{"type":"text","text":"x"}"#
    );
    assert_eq!(
        serde_json::to_string(&Block {
            is_error: true,
            ..tool_result()
        })
        .expect("encode"),
        r#"{"type":"tool_result","text":"output","tool_call_id":"call-1","tool_name":"read","is_error":true}"#
    );
    assert_eq!(
        serde_json::to_string(&Usage {
            input_tokens: 5,
            output_tokens: 2,
            ..Default::default()
        })
        .expect("encode"),
        r#"{"input_tokens":5,"output_tokens":2}"#
    );
    assert_eq!(
        serde_json::to_string(&Usage {
            input_tokens: 5,
            output_tokens: 2,
            cached_input_tokens: 3,
            ..Default::default()
        })
        .expect("encode"),
        r#"{"input_tokens":5,"output_tokens":2,"cached_input_tokens":3}"#
    );
}

#[test]
fn input_id_accepts_only_the_documented_alphabet_and_length() {
    for valid in ["a", "Z9", "in.1_a:b-c", &"x".repeat(128)] {
        assert!(is_input_id(valid), "rejected {valid:?}");
    }
    for invalid in ["", "a b", "a/b", "é", &"x".repeat(129)] {
        assert!(!is_input_id(invalid), "accepted {invalid:?}");
    }
}

#[test]
fn message_input_id_is_checked_for_form_and_role() {
    let user = || Message {
        role: Role::User,
        blocks: vec![Block::text("hi")],
        input_id: "req-1".into(),
        ..Message::default()
    };
    assert_eq!(user().validate(), Ok(()));
    assert_eq!(
        Message {
            role: Role::Context,
            context_type: "fixture".into(),
            ..user()
        }
        .validate(),
        Ok(())
    );
    assert_eq!(
        Message {
            input_id: "a b".into(),
            ..user()
        }
        .validate(),
        Err(ValidationError("input id is malformed"))
    );
    assert_eq!(
        Message {
            role: Role::Assistant,
            ..user()
        }
        .validate(),
        Err(ValidationError(
            "only user and context messages carry an input id"
        ))
    );
}

#[test]
fn context_tokens_before_must_be_nonnegative() {
    let context = || Message {
        role: Role::Context,
        context_type: "fixture".into(),
        blocks: vec![Block::text("x")],
        ..Message::default()
    };
    assert_eq!(
        Message {
            context_tokens_before: 5,
            ..context()
        }
        .validate(),
        Ok(())
    );
    assert_eq!(
        Message {
            context_tokens_before: -1,
            ..context()
        }
        .validate(),
        Err(ValidationError("context tokens before must be nonnegative"))
    );
}

#[test]
fn each_context_only_field_requires_a_context_message() {
    let user = || Message {
        role: Role::User,
        blocks: vec![Block::text("hi")],
        ..Message::default()
    };
    let cases = [
        Message {
            context_type: "fixture".into(),
            ..user()
        },
        Message {
            context_tokens_before: 3,
            ..user()
        },
        Message {
            display: true,
            ..user()
        },
        Message {
            context_metadata: Some(ContextMetadata {
                task_id: "t1".into(),
            }),
            ..user()
        },
    ];
    for (index, message) in cases.iter().enumerate() {
        assert_eq!(
            message.validate(),
            Err(ValidationError(
                "context-only fields require a context message"
            )),
            "case {index}"
        );
    }
}

#[test]
fn user_message_rejects_each_assistant_only_field() {
    let user = || Message {
        role: Role::User,
        blocks: vec![Block::text("hi")],
        ..Message::default()
    };
    for message in [
        Message {
            finish_reason: Some(FinishReason::Stop),
            ..user()
        },
        Message {
            usage: Some(Usage::default()),
            ..user()
        },
    ] {
        assert_eq!(
            message.validate(),
            Err(ValidationError(
                "user message contains assistant-only metadata"
            ))
        );
    }
}

#[test]
fn tool_message_requires_only_tool_result_blocks_and_no_assistant_fields() {
    let tool = || Message {
        role: Role::Tool,
        blocks: vec![tool_result()],
        ..Message::default()
    };
    assert_eq!(tool().validate(), Ok(()));
    for message in [
        Message {
            finish_reason: Some(FinishReason::Stop),
            ..tool()
        },
        Message {
            usage: Some(Usage::default()),
            ..tool()
        },
        Message {
            blocks: Vec::new(),
            ..tool()
        },
        Message {
            blocks: vec![tool_result(), Block::text("x")],
            ..tool()
        },
    ] {
        assert_eq!(
            message.validate(),
            Err(ValidationError("tool result message is malformed"))
        );
    }
}

#[test]
fn image_mime_types_check_their_signatures() {
    assert_eq!(
        image_of(b"\xff\xd8\xff\xe0", "image/jpeg").validate(),
        Ok(())
    );
    assert_eq!(
        image_of(b"RIFF\x04\x00\x00\x00WEBPVP8 ", "image/webp").validate(),
        Ok(())
    );
    for (bytes, mime_type) in [
        (&b"\x89PNG\r\n\x1a\n"[..], "image/jpeg"),
        (b"RIFF\x04\x00\x00\x00WAVE", "image/webp"),
        (b"ABCD\x00\x00\x00\x00WEBP", "image/webp"),
        (&[0u8; 12][..], "image/webp"),
        (b"RIFFWEBP", "image/webp"),
    ] {
        assert_eq!(
            image_of(bytes, mime_type).validate(),
            Err(ValidationError("image block is malformed")),
            "{bytes:?} as {mime_type}"
        );
    }
}

#[test]
fn image_decoded_size_limit_is_ten_mebibytes_inclusive() {
    assert_eq!(MAX_IMAGE_BYTES, 10_485_760);
    let mut bytes = PNG_SIGNATURE.to_vec();
    bytes.resize(MAX_IMAGE_BYTES, 0);
    assert_eq!(image_of(&bytes, "image/png").validate(), Ok(()));
    bytes.push(0);
    assert_eq!(
        image_of(&bytes, "image/png").validate(),
        Err(ValidationError("image block is malformed"))
    );
}
