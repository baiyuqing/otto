//! Request validation and request-local cache tail rules of the Claude encoder.
use super::*;
use otto_core::provider::ProviderError;
use otto_core::remote_compaction::RemoteCompaction;

const INVALID: &str = "unsupported or malformed Claude request content";

fn message(role: Role, blocks: Vec<Block>) -> Message {
    Message {
        role,
        blocks,
        ..Message::default()
    }
}

fn call(id: &str, name: &str, arguments: &str) -> Block {
    Block {
        block_type: BlockType::ToolCall,
        tool_call_id: id.into(),
        tool_name: name.into(),
        arguments: Some(RawValue::from_string(arguments.into()).unwrap()),
        ..Block::default()
    }
}

fn result(id: &str) -> Block {
    Block {
        block_type: BlockType::ToolResult,
        tool_call_id: id.into(),
        text: "result".into(),
        ..Block::default()
    }
}

fn request(messages: Vec<Message>) -> Request {
    Request {
        model: "fixture-model".into(),
        messages,
        ..Request::default()
    }
}

fn assert_invalid(request: &Request) {
    match protocol::build_request(request) {
        Err(ProviderError::Other(text)) => assert_eq!(text, INVALID),
        other => panic!("expected the invalid-content error, got {other:?}"),
    }
}

#[test]
fn either_remote_compaction_field_alone_is_rejected() {
    let base = request(vec![message(Role::User, vec![Block::text("u0")])]);
    assert!(protocol::build_request(&base).is_ok());
    assert_invalid(&Request {
        request_remote_compaction: true,
        ..base.clone()
    });
    assert_invalid(&Request {
        remote_compaction: Some(RemoteCompaction {
            provider: "fixture".into(),
            id: "cmp_1".into(),
            encrypted_content: "opaque".into(),
        }),
        ..base
    });
}

#[test]
fn tool_calls_belong_to_assistant_and_tool_results_to_user_messages() {
    let valid = request(vec![
        message(Role::Assistant, vec![call("c1", "lookup", "{}")]),
        message(Role::Tool, vec![result("c1")]),
    ]);
    assert!(protocol::build_request(&valid).is_ok());
    assert_invalid(&request(vec![message(
        Role::User,
        vec![call("c1", "lookup", "{}")],
    )]));
    assert_invalid(&request(vec![message(Role::Assistant, vec![result("c1")])]));
}

#[test]
fn tool_call_requires_object_arguments_an_id_and_a_name() {
    for arguments in ["[]", "\"text\"", "1", "null"] {
        assert_invalid(&request(vec![message(
            Role::Assistant,
            vec![call("c1", "lookup", arguments)],
        )]));
    }
    assert_invalid(&request(vec![message(
        Role::Assistant,
        vec![call("", "lookup", "{}")],
    )]));
    assert_invalid(&request(vec![message(
        Role::Assistant,
        vec![call("c1", "", "{}")],
    )]));
}

#[test]
fn tool_definition_requires_a_name_and_an_object_schema() {
    let base = request(vec![message(Role::User, vec![Block::text("u0")])]);
    let tool = |name: &str, parameters: Option<&str>| ToolDefinition {
        name: name.into(),
        parameters: parameters.map(|text| RawValue::from_string(text.into()).unwrap()),
        ..ToolDefinition::default()
    };
    let accepted = Request {
        tools: vec![tool("lookup", Some(r#"{"type":"object"}"#))],
        ..base.clone()
    };
    let body = serde_json::to_value(protocol::build_request(&accepted).unwrap()).unwrap();
    assert_eq!(
        body["tools"],
        json!([{"name":"lookup","description":"","input_schema":{"type":"object"}}])
    );
    assert_invalid(&Request {
        tools: vec![tool("", None)],
        ..base.clone()
    });
    assert_invalid(&Request {
        tools: vec![tool("lookup", Some("[]"))],
        ..base
    });
}

/// (message index, block index) of every message block carrying `cache_control`.
fn marked(request: &Request) -> Vec<(usize, usize)> {
    let body = serde_json::to_value(protocol::build_request(request).unwrap()).unwrap();
    let mut found = Vec::new();
    for (m, message) in body["messages"].as_array().unwrap().iter().enumerate() {
        for (b, block) in message["content"].as_array().unwrap().iter().enumerate() {
            if block.get("cache_control").is_some() {
                found.push((m, b));
            }
        }
    }
    found
}

#[test]
fn a_trailing_context_message_directly_behind_a_boundary_gets_no_breakpoint() {
    let messages = vec![
        message(Role::User, vec![Block::text("u0")]),
        message(Role::Assistant, vec![Block::text("a1")]),
        message(Role::Context, vec![Block::text("ctx")]),
    ];
    let behind = Request {
        system_prompt: "sys".into(),
        cache_boundaries: vec![2],
        ..request(messages.clone())
    };
    // Boundary 2 marks the assistant block; the context block stays unmarked.
    assert_eq!(marked(&behind), vec![(1, 0)]);
    // A context message that does not directly follow a boundary is the last block.
    let not_behind = Request {
        cache_boundaries: vec![1],
        ..behind.clone()
    };
    assert_eq!(marked(&not_behind), vec![(0, 0), (2, 0)]);
    // A trailing user message is never request-local.
    let mut user_tail = behind;
    user_tail.messages[2].role = Role::User;
    assert_eq!(marked(&user_tail), vec![(1, 0), (2, 0)]);
}

#[test]
fn a_single_context_message_keeps_its_last_block_breakpoint() {
    // The request-local rule needs a prefix before the context message; with
    // one message, the empty prefix (boundary 0) marks nothing.
    let single = Request {
        cache_boundaries: vec![0],
        ..request(vec![message(Role::Context, vec![Block::text("ctx")])])
    };
    assert_eq!(marked(&single), vec![(0, 0)]);
}
