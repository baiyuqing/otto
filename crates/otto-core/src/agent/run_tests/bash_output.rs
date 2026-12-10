use super::*;
use crate::tool::{PersistedOverride, ToolCall, ToolContentScope, ToolExecution};

struct BashAndRead;

#[async_trait::async_trait]
impl ToolExecutor for BashAndRead {
    fn definitions(&self) -> Vec<ToolDefinition> {
        ["bash", "read"]
            .into_iter()
            .map(|name| ToolDefinition {
                name: name.into(),
                ..ToolDefinition::default()
            })
            .collect()
    }

    async fn execute(&self, call: ToolCall<'_>, _: &dyn OperationControl) -> ToolExecution {
        let (content, persisted, scope) = match call.name {
            "bash" => (
                "bash display only",
                "exit_code: 0",
                ToolContentScope::Frontend,
            ),
            "read" => (
                "one-time excerpt",
                "read record",
                ToolContentScope::NextStep,
            ),
            _ => panic!("unexpected test tool"),
        };
        ToolExecution::completed(ToolResult {
            content: content.into(),
            persisted: Some(PersistedOverride {
                text: persisted.into(),
                scope,
            }),
            ..ToolResult::default()
        })
    }
}

#[derive(Default, Clone)]
struct ToolUsageLog(Arc<Mutex<Vec<Vec<crate::diagnostics::ToolResultUsage>>>>);

impl crate::diagnostics::Diagnostics for ToolUsageLog {
    fn start(
        &self,
        _kind: crate::diagnostics::Kind,
        _operation_id: &str,
        _tool: Option<&str>,
        _provider: &str,
        _model: &str,
    ) -> Arc<dyn crate::diagnostics::Observer> {
        Arc::new(self.clone())
    }
}

impl crate::diagnostics::Observer for ToolUsageLog {
    fn tool_result_usage(&self, usage: &[crate::diagnostics::ToolResultUsage]) {
        self.0.lock().unwrap().push(usage.to_vec());
    }
}

#[tokio::test]
async fn tool_limit_settles_remaining_calls_without_dispatch() {
    let mut batch = Turn::named_tool_call("read", "first", r#"{"path":"one"}"#);
    batch.outcome.as_mut().unwrap().message.blocks.extend(
        Turn::named_tool_call("read", "second", r#"{"path":"two"}"#)
            .outcome
            .unwrap()
            .message
            .blocks,
    );
    let agent = Agent::new(
        FakeProvider::new(vec![batch]),
        BashAndRead,
        MemorySession::new(),
        Options {
            max_tool_calls: Some(1),
            ..Options::default()
        },
    );
    let cancel = CancellationToken::new();
    let result = agent.run("read two paths", &mut |_| {}, &cancel).await;
    let error = result.unwrap_err().to_string();
    assert!(error.contains("tool-call limit reached (1)"), "{error}");
    let messages = agent.session().messages();
    let results: Vec<_> = messages
        .iter()
        .flat_map(|m| &m.blocks)
        .filter(|b| b.block_type == BlockType::ToolResult)
        .collect();
    assert_eq!(results.len(), 2);
    assert_eq!(results[0].text, "read record");
    assert!(results[1].text.contains("tool-call limit reached"));
}

const LEGACY_TEXT: &str = "stdout:\nlegacy stdout\nstderr:\nlegacy stderr\nexit_code: 7";

async fn session_with_legacy_bash_output() -> MemorySession {
    let session = MemorySession::new();
    session
        .append(Message {
            role: Role::User,
            blocks: vec![Block::text("legacy turn")],
            ..Message::default()
        })
        .await
        .unwrap();
    session
        .append(
            Turn::named_tool_call("bash", "old-call", r#"{"command":"legacy"}"#)
                .outcome
                .unwrap()
                .message,
        )
        .await
        .unwrap();
    session
        .append(Message {
            role: Role::Tool,
            blocks: vec![Block {
                block_type: BlockType::ToolResult,
                tool_name: "bash".into(),
                tool_call_id: "old-call".into(),
                text: LEGACY_TEXT.into(),
                ..Block::default()
            }],
            ..Message::default()
        })
        .await
        .unwrap();
    session
}

#[tokio::test]
async fn bash_history_is_summarized_and_read_excerpts_reach_only_the_next_step() {
    let diagnostics = ToolUsageLog::default();
    let agent = Agent::new(
        FakeProvider::new(vec![
            Turn::named_tool_call("bash", "b1", r#"{"command":"first"}"#),
            Turn::named_tool_call("read", "r1", r#"{"path":"log"}"#),
            Turn::named_tool_call("bash", "b2", r#"{"command":"second"}"#),
            Turn::text("done"),
            Turn::text("later turn"),
        ]),
        BashAndRead,
        session_with_legacy_bash_output().await,
        Options {
            diagnostics: Some(Arc::new(diagnostics.clone())),
            ..options()
        },
    );
    let mut events = Vec::new();
    let cancel = CancellationToken::new();
    agent
        .run("begin", &mut |event| events.push(event), &cancel)
        .await
        .unwrap();
    agent.run("again", &mut |_| {}, &cancel).await.unwrap();

    let requests = agent.provider().normal_requests();
    let tool_texts = |request: &Request| -> Vec<String> {
        request
            .messages
            .iter()
            .filter(|message| message.role == Role::Tool)
            .flat_map(|message| &message.blocks)
            .map(|block| block.text.clone())
            .collect()
    };
    for request in &requests {
        let texts = tool_texts(request);
        assert_eq!(texts[0], "exit_code: 7\nHistorical Bash output omitted.");
        assert!(texts.iter().all(|text| !text.contains("bash display only")));
    }
    assert_eq!(tool_texts(&requests[1])[1], "exit_code: 0");
    assert_eq!(tool_texts(&requests[2])[2], "one-time excerpt");
    assert_eq!(tool_texts(&requests[3])[2], "read record");
    assert_eq!(tool_texts(&requests[4])[2], "read record");

    let usage = diagnostics.0.lock().unwrap();
    assert_eq!(usage.len(), requests.len());
    for (groups, request) in usage.iter().zip(&requests) {
        let expected_bytes: usize = tool_texts(request).iter().map(String::len).sum();
        assert_eq!(
            groups.iter().map(|group| group.text_bytes).sum::<usize>(),
            expected_bytes
        );
    }
    for (index, text, repeated) in [
        (2, "one-time excerpt", 0),
        (3, "read record", 1),
        (4, "read record", 1),
    ] {
        let read = usage[index]
            .iter()
            .find(|group| group.tool.as_deref() == Some("read"))
            .unwrap();
        assert_eq!(read.text_bytes, text.len());
        assert_eq!(read.repeated_blocks, repeated);
        assert_eq!(read.repeated_text_bytes, repeated * text.len());
    }

    let stored = agent.session().messages();
    let stored_tools: Vec<_> = stored
        .iter()
        .filter(|message| message.role == Role::Tool)
        .flat_map(|message| &message.blocks)
        .map(|block| block.text.as_str())
        .collect();
    assert_eq!(stored_tools[0], LEGACY_TEXT);
    assert_eq!(stored_tools[2], "read record");
    assert!(!stored_tools.contains(&"one-time excerpt"));
    assert!(events.iter().any(|event| matches!(
        event,
        Event::ToolCallFinished { result, .. } if result.content == "bash display only"
    )));
}

#[tokio::test]
async fn remote_compaction_does_not_consume_or_capture_a_pending_excerpt() {
    let agent = Agent::new(
        FakeProvider::new(vec![
            Turn::named_tool_call("read", "r1", r#"{"path":"log"}"#),
            Turn::overflow(),
            Turn::remote_compaction("checkpoint", "opaque"),
            Turn::text("done"),
            Turn::text("later turn"),
        ])
        .with_remote_compaction(),
        BashAndRead,
        session_with_legacy_bash_output().await,
        Options {
            compaction: CompactionSettings {
                auto: true,
                ..CompactionSettings::default()
            },
            ..options()
        },
    );
    let cancel = CancellationToken::new();
    agent.run("begin", &mut |_| {}, &cancel).await.unwrap();
    agent.run("again", &mut |_| {}, &cancel).await.unwrap();

    let requests = agent.provider().requests();
    assert_eq!(requests.len(), 5);
    let has_excerpt = |request: &Request| {
        request
            .messages
            .iter()
            .flat_map(|message| &message.blocks)
            .any(|block| block.text.contains("one-time excerpt"))
    };
    assert!(has_excerpt(&requests[1]), "failed ordinary handoff");
    assert!(requests[2].request_remote_compaction);
    assert!(
        !has_excerpt(&requests[2]),
        "checkpoint must see summaries only"
    );
    assert!(has_excerpt(&requests[3]), "ordinary retry after checkpoint");
    let retry = serde_json::to_value(crate::openairesponses::protocol::build_request(
        &requests[3],
    ))
    .expect("Responses wire request");
    assert!(retry["input"].as_array().unwrap().iter().any(|item| {
        item["type"] == "message" && item["content"].to_string().contains("one-time excerpt")
    }));
    assert!(!has_excerpt(&requests[4]), "later turn");
    assert!(
        agent
            .session()
            .messages()
            .iter()
            .all(|message| !message.text().contains("one-time excerpt"))
    );
}

#[tokio::test]
async fn remote_compaction_only_receives_a_summary_of_legacy_bash_output() {
    let agent = Agent::new(
        FakeProvider::new(vec![Turn::remote_compaction("checkpoint", "opaque")])
            .with_remote_compaction(),
        BashAndRead,
        session_with_legacy_bash_output().await,
        options(),
    );
    agent
        .compact("", &mut |_| {}, &CancellationToken::new())
        .await
        .unwrap();

    let requests = agent.provider().requests();
    assert!(requests[0].request_remote_compaction);
    let result = &requests[0]
        .messages
        .iter()
        .find(|message| message.role == Role::Tool)
        .unwrap()
        .blocks[0];
    assert_eq!(result.tool_call_id, "old-call");
    assert_eq!(result.text, "exit_code: 7\nHistorical Bash output omitted.");
}
