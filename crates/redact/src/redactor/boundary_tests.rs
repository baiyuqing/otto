//! Tests for the provider-text, local-recall, request-guard, error and stream
//! boundaries of [`Redactor`], one protected field at a time.

use super::*;
use otto_core::model::{
    Block, ContextMetadata, EffectCertainty, FinishReason, Message, OperationDisposition,
    OperationId, Role, ToolDefinition, ToolResultMetadata,
};
use otto_core::redaction::RecallRedaction;
use otto_core::remote_compaction::RemoteCompaction;

/// A configured exact secret. It matches no heuristic detector, so only exact
/// redaction can find it, and it is a valid operation id.
const SECRET: &str = "known-field-secret";

/// A protected field name and the change that puts [`SECRET`] into it.
type FieldMutation<T> = (&'static str, fn(&mut T));

fn redactor() -> Redactor {
    Redactor::new(&[SECRET.to_owned()])
}

fn incomplete() -> Redactor {
    Redactor::with_completeness(&[SECRET.to_owned()], false)
}

fn operation_metadata(operation_id: &str) -> ToolResultMetadata {
    ToolResultMetadata {
        operation_id: Some(OperationId::new(operation_id).expect("valid operation id")),
        disposition: OperationDisposition::Succeeded,
        effect_certainty: EffectCertainty::Completed,
        stop_reason: None,
    }
}

/// A request in which every protected field is set to a safe value.
fn safe_request() -> Request {
    Request {
        model: "model-a".into(),
        system_prompt: "system prose".into(),
        remote_compaction: Some(RemoteCompaction {
            provider: "provider-a".into(),
            id: "compaction-1".into(),
            encrypted_content: "opaque-content".into(),
        }),
        tools: vec![ToolDefinition {
            name: "echo".into(),
            description: "Echoes text.".into(),
            parameters: Some(
                RawValue::from_string(r#"{"type":"object"}"#.to_owned()).expect("valid schema"),
            ),
        }],
        messages: vec![Message {
            id: "message-1".into(),
            role: Role::Assistant,
            context_type: "summary".into(),
            input_id: "input-1".into(),
            finish_reason: Some(FinishReason::Other("custom_reason".into())),
            context_metadata: Some(ContextMetadata {
                task_id: "t1".into(),
            }),
            blocks: vec![Block {
                block_type: BlockType::ToolCall,
                text: "call text".into(),
                tool_call_id: "call-1".into(),
                tool_name: "echo".into(),
                operation_metadata: Some(operation_metadata("operation-1")),
                ..Block::default()
            }],
            ..Message::default()
        }],
        ..Request::default()
    }
}

fn assert_blocked(request: &Request, field: &str) {
    assert!(
        matches!(
            redactor().guard_provider_request(request),
            Err(AgentError::ProviderEgressSecret)
        ),
        "a secret in {field} must refuse the request"
    );
    assert!(
        matches!(
            redactor().guard_provider_request_secrets_only(request),
            Err(AgentError::ProviderEgressSecret)
        ),
        "a secret in {field} must refuse the secrets-only guard"
    );
}

#[test]
fn guard_keeps_a_request_whose_protected_fields_are_all_safe() {
    let request = safe_request();
    let guarded = redactor()
        .guard_provider_request(&request)
        .expect("no protected field holds a secret");
    assert_eq!(guarded, request);
    let guarded = redactor()
        .guard_provider_request_secrets_only(&request)
        .expect("no protected field holds a secret");
    assert_eq!(guarded, request);
}

#[test]
fn guard_refuses_a_secret_in_each_remote_compaction_field() {
    let mutations: [FieldMutation<RemoteCompaction>; 3] = [
        ("remote_compaction.provider", |remote| {
            remote.provider = SECRET.into()
        }),
        ("remote_compaction.id", |remote| remote.id = SECRET.into()),
        ("remote_compaction.encrypted_content", |remote| {
            remote.encrypted_content = SECRET.into()
        }),
    ];
    for (field, mutate) in mutations {
        let mut request = safe_request();
        mutate(
            request
                .remote_compaction
                .as_mut()
                .expect("remote compaction"),
        );
        assert_blocked(&request, field);
    }
}

#[test]
fn guard_refuses_a_secret_in_each_tool_definition_field() {
    let mut request = safe_request();
    request.tools[0].name = SECRET.into();
    assert_blocked(&request, "tool.name");
    let mut request = safe_request();
    request.tools[0].description = format!("Uses {SECRET}.");
    assert_blocked(&request, "tool.description");
}

#[test]
fn guard_refuses_a_secret_in_each_message_field() {
    let mutations: [FieldMutation<Message>; 6] = [
        ("message.id", |message| message.id = SECRET.into()),
        ("message.role", |message| {
            message.role = Role::Other(SECRET.into())
        }),
        ("message.context_type", |message| {
            message.context_type = SECRET.into()
        }),
        ("message.input_id", |message| {
            message.input_id = SECRET.into()
        }),
        ("message.finish_reason", |message| {
            message.finish_reason = Some(FinishReason::Other(SECRET.into()))
        }),
        ("message.context_metadata.task_id", |message| {
            message.context_metadata = Some(ContextMetadata {
                task_id: SECRET.into(),
            })
        }),
    ];
    for (field, mutate) in mutations {
        let mut request = safe_request();
        mutate(&mut request.messages[0]);
        assert_blocked(&request, field);
    }
}

#[test]
fn guard_refuses_a_secret_in_each_block_field() {
    let mutations: [FieldMutation<Block>; 6] = [
        ("block.block_type", |block| {
            block.block_type = BlockType::Other(SECRET.into())
        }),
        ("block.data", |block| block.data = SECRET.into()),
        ("block.mime_type", |block| block.mime_type = SECRET.into()),
        ("block.tool_call_id", |block| {
            block.tool_call_id = SECRET.into()
        }),
        ("block.tool_name", |block| block.tool_name = SECRET.into()),
        ("block.operation_metadata.operation_id", |block| {
            block.operation_metadata = Some(operation_metadata(SECRET))
        }),
    ];
    for (field, mutate) in mutations {
        let mut request = safe_request();
        mutate(&mut request.messages[0].blocks[0]);
        assert_blocked(&request, field);
    }
}

#[test]
fn guard_redacts_a_secret_in_free_text_instead_of_refusing() {
    let mut request = safe_request();
    request.messages[0].blocks[0].text = format!("call {SECRET} now");
    let guarded = redactor()
        .guard_provider_request(&request)
        .expect("free text is redacted");
    assert_eq!(
        guarded.messages[0].blocks[0].text,
        format!("call {REDACTION_MARKER} now")
    );
}

#[test]
fn provider_text_redacts_exact_and_heuristic_secrets() {
    assert_eq!(
        redactor()
            .redact_provider_text("plain prose")
            .expect("safe"),
        "plain prose"
    );
    assert_eq!(
        redactor()
            .redact_provider_text(&format!("uses {SECRET} here"))
            .expect("redactable"),
        format!("uses {REDACTION_MARKER} here")
    );
    let token = format!("sk-{}", "a".repeat(32));
    assert_eq!(
        Redactor::new(&[])
            .redact_provider_text(&format!("key {token} end"))
            .expect("redactable"),
        format!("key {REDACTION_MARKER} end")
    );
    assert!(matches!(
        incomplete().redact_provider_text("plain prose"),
        Err(AgentError::ProviderEgressSecret)
    ));
}

#[test]
fn local_recall_redacts_secrets_and_personal_data() {
    for recall in [
        &redactor() as &dyn RecallRedaction,
        &incomplete() as &dyn RecallRedaction,
    ] {
        let complete = recall.allows_dynamic_content();
        let expected = |text: String| complete.then_some(text);
        assert_eq!(
            recall.redact_local_recall("plain recall text"),
            expected("plain recall text".to_owned())
        );
        assert_eq!(
            recall.redact_local_recall(&format!("recall {SECRET} here")),
            expected(format!("recall {REDACTION_MARKER} here"))
        );
        assert_eq!(
            recall.redact_local_recall("mail alice@example.com today"),
            expected("mail <EMAIL_1> today".to_owned())
        );
    }
    assert!(RecallRedaction::allows_dynamic_content(&redactor()));
    assert!(!RecallRedaction::allows_dynamic_content(&incomplete()));
    assert!(Redactor::new(&[]).allows_dynamic_content());
    assert!(!incomplete().allows_dynamic_content());
    assert_eq!(
        redactor().redact_local_recall("plain recall text"),
        Some("plain recall text".to_owned())
    );
    assert_eq!(incomplete().redact_local_recall("plain recall text"), None);
}

#[test]
fn incomplete_redactor_passes_only_an_empty_compaction_summary_cause_through() {
    let passed = incomplete().redact_error(AgentError::InvalidCompactionSummary(String::new()));
    assert!(
        matches!(&passed, AgentError::InvalidCompactionSummary(cause) if cause.is_empty()),
        "payload-free sentinel must keep its identity: {passed:?}"
    );
    let replaced =
        incomplete().redact_error(AgentError::InvalidCompactionSummary("attacker text".into()));
    assert!(
        matches!(&replaced, AgentError::Redacted { message, .. } if message.is_empty()),
        "a cause with payload must be replaced: {replaced:?}"
    );
    assert_eq!(replaced.to_string(), "");
}

#[test]
fn stream_write_emits_safe_text_before_flush() {
    let redactor = redactor();
    let mut stream = redactor.new_stream();
    assert_eq!(stream.write("plain text "), "plain text ");
    assert_eq!(
        stream.write(&format!("has {SECRET} then more ")),
        format!("has {REDACTION_MARKER} then more ")
    );
    assert_eq!(stream.flush(), "");
}

#[test]
fn stream_prefers_the_longest_secret_at_the_same_position() {
    let redactor = Redactor::new(&["secret".to_owned(), "secret-long".to_owned()]);
    let mut stream = redactor.new_stream();
    let mut output = stream.write("a secret-long b");
    output.push_str(&stream.flush());
    assert_eq!(output, format!("a {REDACTION_MARKER} b"));
    assert_eq!(
        output,
        redactor.redact_string("a secret-long b"),
        "stream and whole-text redaction agree"
    );
}
