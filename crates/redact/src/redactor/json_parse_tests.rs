//! Tests for the JSON cursor shared by [`Redactor::redact_json_strings`] and
//! the provider-egress JSON path: containers, whitespace, string escapes,
//! surrogate pairs and number literals.

use super::*;
use otto_core::model::{Block, Message, Role};

fn redact_json(raw: &str) -> String {
    Redactor::new(&["secret".to_owned()])
        .redact_json_strings(raw)
        .get()
        .to_owned()
}

/// The guarded tool-call arguments, or `None` when the guard refused.
fn guard_arguments(raw: &str) -> Option<String> {
    let request = Request {
        messages: vec![Message {
            role: Role::Assistant,
            blocks: vec![Block {
                block_type: BlockType::ToolCall,
                tool_name: "echo".into(),
                tool_call_id: "call-1".into(),
                arguments: Some(RawValue::from_string(raw.to_owned()).expect("valid JSON")),
                ..Block::default()
            }],
            ..Message::default()
        }],
        ..Request::default()
    };
    let guarded = Redactor::new(&[]).guard_provider_request(&request).ok()?;
    let arguments = guarded.messages[0].blocks[0].arguments.as_ref()?;
    Some(arguments.get().to_owned())
}

const CONTAINERS: &str = r#"{ "items" : [ "a" , "b" ] , "nested" : [ [ 1 , 2 ] , [ ] ] ,
    "empty_object" : { } , "empty_array" : [ ] , "inner" : { "k" : { } } }"#;

/// Whitespace removed and object keys sorted, as `encode_object` documents.
const CONTAINERS_ENCODED: &str = r#"{"empty_array":[],"empty_object":{},"inner":{"k":{}},"items":["a","b"],"nested":[[1,2],[]]}"#;

#[test]
fn json_strings_keep_containers_and_skip_whitespace() {
    assert_eq!(redact_json(CONTAINERS), CONTAINERS_ENCODED);
    assert_eq!(redact_json("[]"), "[]");
    assert_eq!(redact_json("{}"), "{}");
    assert_eq!(redact_json(" [ 1 ] "), "[1]");
}

#[test]
fn egress_arguments_keep_containers_and_skip_whitespace() {
    assert_eq!(
        guard_arguments(CONTAINERS).as_deref(),
        Some(CONTAINERS_ENCODED)
    );
    assert_eq!(guard_arguments("[]").as_deref(), Some("[]"));
    assert_eq!(guard_arguments("{}").as_deref(), Some("{}"));
    assert_eq!(guard_arguments(r#"["a"]"#).as_deref(), Some(r#"["a"]"#));
}

/// Number literals are copied through verbatim.
const NUMBERS: &str = "[0,-0,-1,7,0.25,-0.5e-3,1E+2,-12.5E7]";

#[test]
fn json_number_literals_survive_verbatim() {
    assert_eq!(redact_json(NUMBERS), NUMBERS);
    assert_eq!(guard_arguments(NUMBERS).as_deref(), Some(NUMBERS));
    assert_eq!(redact_json("0"), "0");
    assert_eq!(redact_json("-3"), "-3");
}

#[test]
fn json_short_escapes_decode_and_re_encode() {
    // Every short escape that JSON defines. `\/` decodes to `/`, which the
    // encoder writes unescaped; the others re-encode to the same escape.
    let raw = r#""q\"b\\s\/b\bf\fn\nr\rt\t""#;
    let encoded = r#""q\"b\\s/b\bf\fn\nr\rt\t""#;
    assert_eq!(redact_json(raw), encoded);
    assert_eq!(guard_arguments(raw).as_deref(), Some(encoded));
}

#[test]
fn json_raw_control_character_in_a_string_fails_closed() {
    assert_eq!(redact_json("\"a\u{1}b\""), "null");
    assert_eq!(redact_json("[\"tab\tinside\"]"), "null");
}

#[test]
fn json_surrogate_pair_decodes_to_one_rune() {
    // U+1F600 is the pair D83D DE00: 0x10000 + (0x3D << 10) + 0x200.
    assert_eq!(redact_json(r#""\ud83d\ude00""#), "\"\u{1F600}\"");
    assert_eq!(redact_json(r#"["x\uD83D\uDE00y"]"#), "[\"x\u{1F600}y\"]");
}

#[test]
fn json_high_surrogate_without_a_following_escape_becomes_replacement() {
    // The high surrogate is followed by `Xu`, not `\u`, so it is unpaired and
    // `Xude00` stays literal text.
    assert_eq!(redact_json(r#""\ud83dXude00""#), "\"\u{FFFD}Xude00\"");
    // The high surrogate is followed by `\x`, which is not a JSON escape.
    assert_eq!(redact_json(r#""\ud83d\xde00""#), "null");
    // The following escape is not a low surrogate: two separate runes.
    assert_eq!(redact_json(r#""\ud83d\u0041""#), "\"\u{FFFD}A\"");
    // A lone low surrogate.
    assert_eq!(redact_json(r#""\ude00""#), "\"\u{FFFD}\"");
}
