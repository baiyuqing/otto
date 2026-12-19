//! Context tests: interrupted tool-call repair and tool-argument shape checks.

use super::*;
use crate::codec::decode_pi_entry;
use serde_json::json;

fn decode(line: serde_json::Value) -> PiEntry {
    decode_pi_entry(line.to_string().as_bytes()).expect("entry decodes")
}

fn line(id: &str, parent_id: Option<&str>, message: serde_json::Value) -> PiEntry {
    decode(json!({
        "type": "message", "id": id, "parentId": parent_id,
        "timestamp": "2026-08-27T12:00:00Z", "message": message,
    }))
}

#[test]
fn a_result_answers_only_the_call_with_its_own_id_and_name() {
    // Two calls share the tool name; the stored result answers the second.
    // Only the first is unanswered, and history continues after it.
    let entries = [
        line(
            "0000000a",
            None,
            json!({"role": "user", "content": "go", "timestamp": 1}),
        ),
        line(
            "0000000b",
            Some("0000000a"),
            json!({
                "role": "assistant", "api": "openai-completions",
                "provider": "openai-compatible", "model": "m", "stopReason": "toolUse",
                "timestamp": 1,
                "content": [
                    {"type": "toolCall", "id": "c1", "name": "read", "arguments": {}},
                    {"type": "toolCall", "id": "c2", "name": "read", "arguments": {}},
                ],
                "usage": {"input": 1, "output": 1, "cacheRead": 0, "cacheWrite": 0,
                    "totalTokens": 2,
                    "cost": {"input": 0, "output": 0, "cacheRead": 0, "cacheWrite": 0, "total": 0}},
            }),
        ),
        line(
            "0000000c",
            Some("0000000b"),
            json!({
                "role": "toolResult", "toolCallId": "c2", "toolName": "read",
                "content": [{"type": "text", "text": "second"}], "isError": false, "timestamp": 1,
            }),
        ),
        line(
            "0000000d",
            Some("0000000c"),
            json!({"role": "user", "content": "next", "timestamp": 1}),
        ),
    ];
    let (resolved, warnings) =
        build_context(&entries, "0000000d").expect("the dangling call is repaired");
    assert_eq!(
        warnings
            .iter()
            .map(|warning| warning.message.as_str())
            .collect::<Vec<_>>(),
        ["repaired dangling tool call c1 in memory; the stored history keeps the gap"]
    );
    let results: Vec<(&str, &str)> = resolved
        .messages
        .iter()
        .filter(|message| message.role == Role::Tool)
        .flat_map(|message| &message.blocks)
        .map(|block| (block.tool_call_id.as_str(), block.text.as_str()))
        .collect();
    assert_eq!(
        results,
        [("c2", "second"), ("c1", MAY_HAVE_RUN_TOOL_RESULT_TEXT)]
    );
    // The stand-in's id is derived from the assistant message that made the call.
    let tool_ids: Vec<&str> = resolved
        .messages
        .iter()
        .filter(|message| message.role == Role::Tool)
        .map(|message| message.id.as_str())
        .collect();
    assert_eq!(tool_ids, ["0000000c", "0000000b-repair-0"]);
}

#[test]
fn tool_arguments_must_be_one_json_object() {
    let raw = |text: &str| RawValue::from_string(text.to_owned()).expect("fixture is JSON");
    assert!(!valid_tool_arguments(None));
    for accepted in ["{}", r#"{"path":"a.go"}"#, " { \"n\": 1 } "] {
        assert!(valid_tool_arguments(Some(&raw(accepted))), "{accepted}");
    }
    for rejected in ["[]", "\"{}\"", "null", "1"] {
        assert!(!valid_tool_arguments(Some(&raw(rejected))), "{rejected}");
    }
}
