//! Size limits, typed encoding of every entry kind, and the message, usage and
//! diagnostic field rules of the Pi v3 codec.

use serde_json::value::RawValue;

use super::tests::{fixture, read_pi_fixture};
use super::*;
use crate::pi::{
    PiBranchSummary, PiCompaction, PiEntry, PiHeader, PiMessage, PiThinkingLevelChange,
    decode_pi_otto_details,
};

const BASE: &str = r#""id":"e0000001","parentId":null,"timestamp":"2026-08-27T12:00:00Z""#;
const ZERO_COST: &str = r#"{"input":0,"output":0,"cacheRead":0,"cacheWrite":0,"total":0}"#;

fn raw(json: &str) -> Box<RawValue> {
    RawValue::from_string(json.to_owned()).expect("raw JSON")
}

/// A `message` entry line around `message`, a JSON object without braces.
fn message_entry(message: &str) -> String {
    format!(r#"{{"type":"message",{BASE},"message":{{{message}}}}}"#)
}

/// An assistant message entry with the given usage object and extra fields.
fn assistant_entry(usage: &str, extra: &str) -> String {
    message_entry(&format!(
        concat!(
            r#""role":"assistant","content":[],"api":"openai-completions","#,
            r#""provider":"openai-compatible","model":"test","usage":{},"#,
            r#""stopReason":"stop"{},"timestamp":1"#,
        ),
        usage, extra
    ))
}

fn zero_usage() -> String {
    format!(
        r#"{{"input":0,"output":0,"cacheRead":0,"cacheWrite":0,"totalTokens":0,"cost":{ZERO_COST}}}"#
    )
}

fn decode_error(input: &str) -> PiError {
    decode_pi_entry(input.as_bytes()).expect_err(input)
}

/// `json` followed by spaces up to exactly `length` bytes. JSON allows
/// trailing whitespace, so the padded record decodes to the same value.
fn padded(json: &[u8], length: usize) -> Vec<u8> {
    let mut data = json.to_vec();
    data.resize(length, b' ');
    data
}

// -- size limits -------------------------------------------------------------

#[test]
fn a_file_of_exactly_the_file_limit_is_not_rejected_for_its_size() {
    // One record without LF of MAX_SESSION_FILE_BYTES bytes: the file limit
    // allows it, so the entry limit is the rule that rejects it.
    let data = vec![b'x'; MAX_SESSION_FILE_BYTES];
    let error = decode_pi_file(&data).expect_err("record over the entry limit accepted");
    assert_eq!(error.kind(), PiErrorKind::EntryTooLarge);
}

#[test]
fn a_raw_header_of_exactly_the_entry_limit_is_re_emitted() {
    let decoded = read_pi_fixture("linear.jsonl");
    let header = PiHeader {
        raw: padded(&decoded.header.raw, MAX_SESSION_ENTRY_BYTES),
        ..decoded.header.clone()
    };
    let encoded = encode_pi_record(PiRecord::Header(&header)).expect("header at the limit");
    assert_eq!(encoded, header.raw);

    let over = PiHeader {
        raw: padded(&decoded.header.raw, MAX_SESSION_ENTRY_BYTES + 1),
        ..decoded.header
    };
    let error = encode_pi_record(PiRecord::Header(&over)).expect_err("header over the limit");
    assert_eq!(error.kind(), PiErrorKind::EntryTooLarge);
}

#[test]
fn a_raw_entry_of_exactly_the_entry_limit_is_re_emitted() {
    let decoded = read_pi_fixture("linear.jsonl");
    let entry = PiEntry {
        raw: padded(&decoded.entries[0].raw, MAX_SESSION_ENTRY_BYTES),
        ..decoded.entries[0].clone()
    };
    let encoded = encode_pi_record(PiRecord::Entry(&entry)).expect("entry at the limit");
    assert_eq!(encoded, entry.raw);
}

// -- typed encoding ----------------------------------------------------------

/// The fixture entry of `type_name` in tree.jsonl with its captured bytes
/// cleared, so the encoder must build the line from the typed payload.
fn typed_tree_entry(type_name: &str) -> PiEntry {
    let mut entry = read_pi_fixture("tree.jsonl")
        .entries
        .into_iter()
        .find(|entry| entry.type_name == type_name)
        .unwrap_or_else(|| panic!("no {type_name} entry"));
    entry.raw.clear();
    entry
}

#[test]
fn a_typed_thinking_level_change_encodes_with_sorted_fields() {
    let entry = typed_tree_entry("thinking_level_change");
    assert_eq!(
        entry.thinking_level_change,
        Some(PiThinkingLevelChange {
            thinking_level: "high".into()
        })
    );
    let encoded = encode_pi_record(PiRecord::Entry(&entry)).expect("encode");
    assert_eq!(
        String::from_utf8(encoded).expect("utf-8"),
        concat!(
            r#"{"id":"a0000006","parentId":"a0000005","thinkingLevel":"high","#,
            r#""timestamp":"2026-08-27T09:00:06Z","type":"thinking_level_change"}"#,
        )
    );
}

#[test]
fn a_typed_branch_summary_encodes_with_sorted_fields() {
    let mut entry = typed_tree_entry("branch_summary");
    let summary = entry.branch_summary.as_mut().expect("payload");
    summary.usage = None;
    let encoded = encode_pi_record(PiRecord::Entry(&entry)).expect("encode");
    assert_eq!(
        String::from_utf8(encoded).expect("utf-8"),
        concat!(
            r#"{"fromId":"a0000003","id":"a0000007","parentId":"a0000006","#,
            r#""summary":"inactive work was abandoned","timestamp":"2026-08-27T09:00:07Z","#,
            r#""type":"branch_summary"}"#,
        )
    );

    let built = PiEntry {
        type_name: "branch_summary".into(),
        id: "e0000002".into(),
        timestamp: "2026-08-27T12:00:00Z".into(),
        branch_summary: Some(Box::new(PiBranchSummary {
            from_id: "e0000001".into(),
            summary: "left".into(),
            ..PiBranchSummary::default()
        })),
        ..PiEntry::default()
    };
    let decoded = decode_pi_entry(&encode_pi_record(PiRecord::Entry(&built)).expect("encode"))
        .expect("decode");
    let payload = decoded.branch_summary.expect("payload");
    assert_eq!(
        (payload.from_id.as_str(), payload.summary.as_str()),
        ("e0000001", "left")
    );
}

fn compaction_entry(compaction: PiCompaction) -> PiEntry {
    PiEntry {
        type_name: "compaction".into(),
        id: "e0000002".into(),
        timestamp: "2026-08-27T12:00:00Z".into(),
        compaction: Some(Box::new(compaction)),
        ..PiEntry::default()
    }
}

#[test]
fn a_typed_retained_tail_is_written_and_an_empty_one_is_omitted() {
    let tail_message = PiMessage {
        role: "user".into(),
        content: Some(raw(r#""kept""#)),
        timestamp: 1,
        ..PiMessage::default()
    };
    let entry = compaction_entry(PiCompaction {
        summary: "summary".into(),
        tokens_before: 7,
        retained_tail: Some(vec![tail_message]),
        ..PiCompaction::default()
    });
    let encoded = encode_pi_record(PiRecord::Entry(&entry)).expect("encode tail-only checkpoint");
    let text = String::from_utf8(encoded.clone()).expect("utf-8");
    assert!(
        text.contains(r#""retainedTail":[{"role":"user","content":"kept","timestamp":1}]"#),
        "{text}"
    );
    let tail = decode_pi_entry(&encoded)
        .expect("decode")
        .compaction
        .expect("compaction")
        .retained_tail
        .expect("tail");
    assert_eq!(tail.len(), 1);
    assert_eq!(tail[0].content_text.as_deref(), Some("kept"));

    let empty_tail = compaction_entry(PiCompaction {
        summary: "summary".into(),
        tokens_before: 7,
        first_kept_entry_id: Some("e0000001".into()),
        retained_tail: Some(Vec::new()),
        ..PiCompaction::default()
    });
    let encoded = encode_pi_record(PiRecord::Entry(&empty_tail)).expect("encode");
    let text = String::from_utf8(encoded).expect("utf-8");
    assert!(!text.contains("retainedTail"), "{text}");
}

// -- usage and cost ----------------------------------------------------------

#[test]
fn cost_values_are_decoded_unchanged() {
    let usage = r#"{"input":3,"output":2,"cacheRead":1,"cacheWrite":0,"totalTokens":6,"cost":{"input":0.25,"output":0.5,"cacheRead":0.125,"cacheWrite":2,"total":2.875}}"#;
    let entry = decode_pi_entry(assistant_entry(usage, "").as_bytes()).expect("decode");
    let usage = entry.message.expect("message").usage.expect("usage");
    assert_eq!(
        (usage.cost.input, usage.cost.output, usage.cost.cache_read),
        (0.25, 0.5, 0.125)
    );
    assert_eq!((usage.cost.cache_write, usage.cost.total), (2.0, 2.875));
}

#[test]
fn every_cost_field_is_required_to_be_a_number() {
    for field in ["input", "output", "cacheRead", "cacheWrite", "total"] {
        let mut cost: serde_json::Map<String, serde_json::Value> =
            serde_json::from_str(ZERO_COST).expect("cost");
        cost.remove(field);
        let cost = serde_json::Value::Object(cost);
        let usage = format!(
            r#"{{"input":0,"output":0,"cacheRead":0,"cacheWrite":0,"totalTokens":0,"cost":{cost}}}"#
        );
        let error = decode_error(&assistant_entry(&usage, ""));
        assert_eq!(error.kind(), PiErrorKind::Invalid, "{field}");
        assert!(
            error.to_string().contains(&format!(
                "message entry.message.usage.cost.{field} must be a number"
            )),
            "{field}: {error}"
        );
    }
}

// -- assistant fields --------------------------------------------------------

#[test]
fn a_null_end_turn_is_rejected_and_a_boolean_accepted() {
    let error = decode_error(&assistant_entry(&zero_usage(), r#","endTurn":null"#));
    assert_eq!(error.kind(), PiErrorKind::Invalid);
    assert!(
        error
            .to_string()
            .contains("message entry.message.endTurn must be a boolean"),
        "{error}"
    );
    let entry = decode_pi_entry(assistant_entry(&zero_usage(), r#","endTurn":true"#).as_bytes())
        .expect("boolean endTurn");
    assert_eq!(entry.message.expect("message").end_turn, Some(true));
}

#[test]
fn well_formed_diagnostics_are_accepted() {
    let diagnostics = concat!(
        r#","diagnostics":[{"type":"warning","timestamp":1},"#,
        r#"{"type":"error","timestamp":2,"error":{"message":"failed","code":"E_PROVIDER"}},"#,
        r#"{"type":"error","timestamp":3,"error":{"message":"failed","code":429}}]"#,
    );
    let entry = decode_pi_entry(assistant_entry(&zero_usage(), diagnostics).as_bytes())
        .expect("valid diagnostics");
    assert!(entry.message.expect("message").diagnostics.is_some());
}

#[test]
fn diagnostics_that_are_not_an_array_or_carry_a_boolean_code_are_rejected() {
    let cases = [
        (
            r#","diagnostics":{}"#,
            "message entry.message.diagnostics must be an array",
        ),
        (
            r#","diagnostics":[{"type":"error","timestamp":1,"error":{"message":"m","code":true}}]"#,
            "message entry.message.diagnostics[0].error.code must be a string or number",
        ),
    ];
    for (extra, want) in cases {
        let error = decode_error(&assistant_entry(&zero_usage(), extra));
        assert_eq!(error.kind(), PiErrorKind::Invalid, "{extra}");
        assert!(error.to_string().contains(want), "{extra}: {error}");
    }
}

// -- tool result and summary roles -------------------------------------------

#[test]
fn a_tool_result_decodes_its_content_blocks() {
    let input = message_entry(concat!(
        r#""role":"toolResult","toolCallId":"call-1","toolName":"read","#,
        r#""content":[{"type":"text","text":"file body"}],"isError":false,"#,
        r#""addedToolNames":["write"],"timestamp":1"#,
    ));
    let message = decode_pi_entry(input.as_bytes())
        .expect("decode")
        .message
        .expect("message");
    assert_eq!(message.content_blocks.len(), 1);
    assert_eq!(message.content_blocks[0].text, "file body");
    assert_eq!(message.added_tool_names, ["write"]);
}

#[test]
fn a_tool_result_without_its_required_fields_is_rejected() {
    let cases = [
        (
            r#""role":"toolResult","toolCallId":"call-1","content":[],"isError":false,"timestamp":1"#,
            "message entry.message.toolName must be a string",
        ),
        (
            r#""role":"toolResult","toolCallId":"call-1","toolName":"read","content":[],"timestamp":1"#,
            "message entry.message.isError must be a boolean",
        ),
        (
            r#""role":"toolResult","toolCallId":"call-1","toolName":"read","isError":false,"timestamp":1"#,
            "message entry.message.content must be present",
        ),
    ];
    for (message, want) in cases {
        let error = decode_error(&message_entry(message));
        assert_eq!(error.kind(), PiErrorKind::Invalid, "{message}");
        assert!(error.to_string().contains(want), "{message}: {error}");
    }
}

#[test]
fn a_branch_summary_message_requires_its_summary_and_source() {
    let input = message_entry(
        r#""role":"branchSummary","summary":"abandoned","fromId":"e0000000","timestamp":1"#,
    );
    let message = decode_pi_entry(input.as_bytes())
        .expect("branchSummary role")
        .message
        .expect("message");
    assert_eq!(
        (message.summary.as_str(), message.from_id.as_str()),
        ("abandoned", "e0000000")
    );

    let error = decode_error(&message_entry(
        r#""role":"branchSummary","summary":"abandoned","timestamp":1"#,
    ));
    assert!(
        error
            .to_string()
            .contains("message entry.message.fromId must be a string"),
        "{error}"
    );
}

// -- Otto details ------------------------------------------------------------

#[test]
fn any_single_outcome_field_requires_the_full_outcome() {
    let cases = [
        (
            r#"{"otto":{"disposition":"succeeded"}}"#,
            "operation effect certainty is required",
        ),
        (
            r#"{"otto":{"effectCertainty":"completed"}}"#,
            "operation disposition is required",
        ),
        (
            r#"{"otto":{"stopReason":"deadline"}}"#,
            "operation disposition is required",
        ),
        (
            r#"{"otto":{"operationId":"op_1"}}"#,
            "operation disposition is required",
        ),
    ];
    for (details, want) in cases {
        let error = decode_pi_otto_details(Some(&raw(details))).expect_err(details);
        assert_eq!(error.kind(), PiErrorKind::Invalid, "{details}");
        assert!(error.to_string().contains(want), "{details}: {error}");
    }
    let complete = decode_pi_otto_details(Some(&raw(
        r#"{"otto":{"disposition":"succeeded","effectCertainty":"completed"}}"#,
    )))
    .expect("complete outcome")
    .expect("otto block");
    assert!(complete.disposition.is_some() && complete.effect_certainty.is_some());
}

#[test]
fn every_typed_tree_entry_encodes_the_fields_of_its_fixture_line() {
    let lines: Vec<&[u8]> = fixture("tree.jsonl")
        .strip_suffix(b"\n")
        .expect("LF")
        .split(|byte| *byte == b'\n')
        .skip(1)
        .collect();
    let decoded = read_pi_fixture("tree.jsonl");
    assert_eq!(decoded.entries.len(), lines.len());
    for (entry, line) in decoded.entries.iter().zip(lines) {
        let typed = PiEntry {
            raw: Vec::new(),
            ..entry.clone()
        };
        let encoded = encode_pi_record(PiRecord::Entry(&typed))
            .unwrap_or_else(|error| panic!("{}: {error}", entry.type_name));
        let keys = |raw: &[u8]| {
            decode_object(raw, "test")
                .expect("object")
                .into_keys()
                .collect::<Vec<_>>()
        };
        assert_eq!(keys(&encoded), keys(line), "{}", entry.type_name);
    }
}

#[test]
fn a_file_record_of_exactly_the_entry_limit_is_decoded() {
    let mut data = fixture("linear.jsonl").to_vec();
    let entry = decode_pi_entry(
        fixture("linear.jsonl")
            .split(|byte| *byte == b'\n')
            .nth(1)
            .expect("line 2"),
    )
    .expect("entry");
    data.extend_from_slice(&padded(&entry.raw, MAX_SESSION_ENTRY_BYTES));
    let decoded = decode_pi_file(&data).expect("record at the entry limit");
    assert_eq!(decoded.entries.len(), 5);
}
