//! Framing limits, event emission, stop reasons, response identity, array
//! decoding and the overflow body cap of the Claude decoders.
use super::{decode, event, start, stop};
use crate::codec::claude::{
    overflow::{MAX_ERROR_BODY, classify_overflow},
    stream::{MAX_EVENT_BYTES, StreamAssembler, StreamError},
    tool_input::{ToolInputError, ToolInputFailure, ToolInputFailureKind},
};
use otto_core::model::{Block, BlockType, FinishReason, Role};
use otto_core::provider::{ContextOverflowError, StreamEvent};
use serde_json::{json, value::RawValue};

fn text_block(index: u64, text: &str) -> String {
    event(json!({"type":"content_block_start","index":index,
        "content_block":{"type":"text","text":text}}))
}
fn text_delta(index: u64, text: &str) -> String {
    event(json!({"type":"content_block_delta","index":index,
        "delta":{"type":"text_delta","text":text}}))
}
fn tool_block(index: u64, input: serde_json::Value) -> String {
    event(json!({"type":"content_block_start","index":index,
        "content_block":{"type":"tool_use","id":"call_1","name":"lookup","input":input}}))
}
fn input_delta(index: u64, fragment: &str) -> String {
    event(json!({"type":"content_block_delta","index":index,
        "delta":{"type":"input_json_delta","partial_json":fragment}}))
}
fn decode_with_events(
    body: &str,
) -> (
    Result<otto_core::provider::Response, StreamError>,
    Vec<StreamEvent>,
) {
    let mut events = Vec::new();
    let mut assembler = StreamAssembler::new();
    if let Err(error) = assembler.push(body.as_bytes(), &mut |event| events.push(event)) {
        return (Err(error), events);
    }
    let response = assembler.finish(&mut |event| events.push(event));
    (response, events)
}
fn tool_input_error(body: &str) -> ToolInputError {
    match decode(body).unwrap_err() {
        StreamError::MalformedArguments(error) => error,
        error => panic!("unexpected error {error}"),
    }
}
fn padded(prefix: &str, length: usize) -> String {
    format!("{prefix}{}", " ".repeat(length - prefix.len()))
}

#[test]
fn multiline_data_may_total_exactly_the_event_limit() {
    // Two data lines joined by one LF: MAX/2 + 1 + (MAX/2 - 1) = MAX_EVENT_BYTES.
    let first = padded("{\"type\":\"ping\",", MAX_EVENT_BYTES / 2);
    let second = padded("\"n\":1}", MAX_EVENT_BYTES / 2 - 1);
    let body = start() + &format!("data: {first}\ndata: {second}\n\n") + &stop("end_turn");
    assert_eq!(
        decode(&body).unwrap().message.finish_reason,
        Some(FinishReason::Stop)
    );
    // One more byte exceeds the limit.
    let longer = padded("\"n\":1}", MAX_EVENT_BYTES / 2);
    let mut assembler = StreamAssembler::new();
    assert_eq!(
        assembler.push(
            format!("data: {first}\ndata: {longer}\n").as_bytes(),
            &mut |_| {}
        ),
        Err(StreamError::Limit)
    );
}

#[test]
fn data_lines_are_joined_with_a_line_feed() {
    // Joined with LF, "1\n2" is two adjacent numbers: invalid JSON.
    let split_number =
        start() + "data: {\"type\":\"ping\",\"n\":1\ndata: 2}\n\n" + &stop("end_turn");
    assert_eq!(decode(&split_number), Err(StreamError::Decode));
    // LF between tokens is JSON whitespace.
    let split_tokens =
        start() + "data: {\"type\":\"ping\",\"n\":1,\ndata: \"m\":2}\n\n" + &stop("end_turn");
    assert!(decode(&split_tokens).is_ok());
}

#[test]
fn a_text_block_start_emits_only_non_empty_initial_text() {
    let body = start()
        + &text_block(0, "abc")
        + &text_delta(0, " d")
        + &text_block(1, "")
        + &text_delta(1, "x")
        + &stop("end_turn");
    let (response, events) = decode_with_events(&body);
    assert_eq!(
        events,
        vec![
            StreamEvent::TextDelta { text: "abc".into() },
            StreamEvent::TextDelta { text: " d".into() },
            StreamEvent::TextDelta { text: "x".into() },
        ]
    );
    assert_eq!(
        response.unwrap().message.blocks,
        vec![Block::text("abc d"), Block::text("x")]
    );
}

#[test]
fn a_tool_use_start_requires_both_a_non_empty_id_and_name() {
    let rejected =
        StreamError::Sequence("content_block_start: empty tool id/name or duplicate tool id");
    for (id, name) in [("", "lookup"), ("call_1", ""), ("", "")] {
        let block = event(json!({"type":"content_block_start","index":0,
            "content_block":{"type":"tool_use","id":id,"name":name,"input":{}}}));
        assert_eq!(decode(&(start() + &block)), Err(rejected.clone()));
    }
}

#[test]
fn the_response_carries_message_id_role_and_tool_call_identity() {
    let body =
        start() + &tool_block(0, json!({})) + &input_delta(0, "{\"q\":1}") + &stop("tool_use");
    let (response, events) = decode_with_events(&body);
    let message = response.unwrap().message;
    assert_eq!(message.id, "msg_1");
    assert_eq!(message.role, Role::Assistant);
    assert_eq!(message.finish_reason, Some(FinishReason::ToolCalls));
    assert_eq!(
        message.blocks,
        vec![Block {
            block_type: BlockType::ToolCall,
            tool_call_id: "call_1".into(),
            tool_name: "lookup".into(),
            arguments: Some(RawValue::from_string("{\"q\":1}".into()).unwrap()),
            ..Block::default()
        }]
    );
    assert_eq!(
        events,
        vec![StreamEvent::ToolCallDelta {
            tool_call_id: "call_1".into(),
            tool_name: "lookup".into(),
            arguments: "{\"q\":1}".into(),
        }]
    );
}

#[test]
fn malformed_tool_input_reports_each_allowlisted_stop_reason() {
    for reason in [
        "end_turn",
        "stop_sequence",
        "tool_use",
        "max_tokens",
        "pause_turn",
        "refusal",
        "model_context_window_exceeded",
    ] {
        let body = start() + &tool_block(0, json!({})) + &input_delta(0, "[]") + &stop(reason);
        let error = tool_input_error(&body);
        assert_eq!(
            error,
            ToolInputError {
                index: 0,
                failure: ToolInputFailure {
                    kind: ToolInputFailureKind::NonObject,
                    line: 0,
                    column: 0,
                },
                stop_reason: reason,
                output_tokens: Some(7),
            }
        );
        assert_eq!(
            error.to_string(),
            format!(
                "malformed Claude tool input: non_object (block=0, line=0, column=0, stop_reason={reason}, output_tokens=7)"
            )
        );
    }
    let body = start() + &tool_block(0, json!({})) + &input_delta(0, "[]") + &stop("future_reason");
    assert_eq!(tool_input_error(&body).stop_reason, "unknown");
}

#[test]
fn arrays_are_decoded_element_by_element() {
    let arguments = "{\"items\":[{\"a\":1},{\"a\":2}],\"empty\":[]}";
    let body = start() + &tool_block(0, json!({})) + &input_delta(0, arguments) + &stop("tool_use");
    let blocks = decode(&body).unwrap().message.blocks;
    assert_eq!(blocks[0].arguments.as_ref().unwrap().get(), arguments);
    // A duplicate key inside an array element is still found.
    let duplicate = start()
        + &tool_block(0, json!({}))
        + &input_delta(0, "{\"items\":[{\"a\":1,\"a\":2}]}")
        + &stop("tool_use");
    assert_eq!(
        tool_input_error(&duplicate).failure.kind,
        ToolInputFailureKind::DuplicateKey
    );
    // Arrays in the overflow body are accepted.
    let overflow = br#"{"error":{"type":"invalid_request_error","message":"prompt is too long: 3 tokens > 2 maximum","details":[1,{"k":[]}]}}"#;
    assert_eq!(classify_overflow(400, overflow).unwrap().current_tokens, 3);
}

#[test]
fn the_overflow_body_cap_is_inclusive() {
    let base = r#"{"type":"error","error":{"type":"invalid_request_error","message":"prompt is too long: 210000 tokens > 200000 maximum"}}"#;
    let at_cap = padded(base, MAX_ERROR_BODY);
    assert_eq!(
        classify_overflow(400, at_cap.as_bytes()),
        Some(ContextOverflowError {
            status: 400,
            code: "invalid_request_error".into(),
            current_tokens: 210000,
            maximum_tokens: 200000,
        })
    );
    let over_cap = padded(base, MAX_ERROR_BODY + 1);
    assert_eq!(classify_overflow(400, over_cap.as_bytes()), None);
}
