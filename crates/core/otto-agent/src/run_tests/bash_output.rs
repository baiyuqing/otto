use super::*;
use otto_core::tool::{PersistedOverride, ToolCall, ToolExecution};

/// `bash` returns its output with no transcript override; `read` returns a
/// live excerpt with a shorter transcript override.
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
        ToolExecution::completed(match call.name {
            "bash" => ToolResult {
                content: "bash output".into(),
                ..ToolResult::default()
            },
            "read" => ToolResult {
                content: "live excerpt".into(),
                persisted: Some(PersistedOverride::turn("read record")),
                ..ToolResult::default()
            },
            _ => panic!("unexpected test tool"),
        })
    }
}

#[derive(Default, Clone)]
struct ToolUsageLog(Arc<Mutex<Vec<Vec<otto_core::diagnostics::ToolResultUsage>>>>);

impl otto_core::diagnostics::Diagnostics for ToolUsageLog {
    fn start(
        &self,
        _kind: otto_core::diagnostics::Kind,
        _operation_id: &str,
        _tool: Option<&str>,
        _provider: &str,
        _model: &str,
    ) -> Arc<dyn otto_core::diagnostics::Observer> {
        Arc::new(self.clone())
    }
}

impl otto_core::diagnostics::Observer for ToolUsageLog {
    fn tool_result_usage(&self, usage: &[otto_core::diagnostics::ToolResultUsage]) {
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

const STORED_TEXT: &str = "stdout:\nlegacy stdout\nstderr:\nlegacy stderr\nexit_code: 7";

async fn session_with_stored_process_output() -> MemorySession {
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
                text: STORED_TEXT.into(),
                ..Block::default()
            }],
            ..Message::default()
        })
        .await
        .unwrap();
    session
}

#[tokio::test]
async fn stored_output_reaches_the_model_and_live_text_lasts_for_the_turn() {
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
        session_with_stored_process_output().await,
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
        assert_eq!(texts[0], STORED_TEXT);
    }
    assert_eq!(tool_texts(&requests[1])[1], "bash output");
    assert_eq!(tool_texts(&requests[2])[2], "live excerpt");
    assert_eq!(tool_texts(&requests[3])[2], "live excerpt");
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
        (2, "live excerpt", 0),
        (3, "live excerpt", 1),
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
    assert_eq!(stored_tools[0], STORED_TEXT);
    assert_eq!(stored_tools[1], "bash output");
    assert_eq!(stored_tools[2], "read record");
    assert!(!stored_tools.contains(&"live excerpt"));
    assert!(events.iter().any(|event| matches!(
        event,
        Event::ToolCallFinished { result, .. } if result.content == "live excerpt"
    )));
}

#[tokio::test]
async fn remote_compaction_receives_stored_process_output() {
    let agent = Agent::new(
        FakeProvider::new(vec![Turn::remote_compaction("checkpoint", "opaque")])
            .with_remote_compaction(),
        BashAndRead,
        session_with_stored_process_output().await,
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
    assert_eq!(result.text, STORED_TEXT);
}
