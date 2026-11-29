//! Run-loop tests: an `after_tool` replacement reaches the model, the
//! transcript and the frontend for every content scope.

use super::*;
use crate::agent::hooks::{Hooks, Response as HookResponse};
use crate::tool::{PersistedOverride, ToolCall, ToolContentScope, ToolExecution};

const HOOK_TEXT: &str = "hook text";

/// Serves one tool per content scope; each returns a live text and a
/// different transcript override.
struct ScopedTools;

const SCOPES: [(&str, ToolContentScope); 3] = [
    ("turn_tool", ToolContentScope::Turn),
    ("next_step_tool", ToolContentScope::NextStep),
    ("frontend_tool", ToolContentScope::Frontend),
];

#[async_trait::async_trait]
impl ToolExecutor for ScopedTools {
    fn definitions(&self) -> Vec<ToolDefinition> {
        SCOPES
            .into_iter()
            .map(|(name, _)| ToolDefinition {
                name: name.into(),
                ..ToolDefinition::default()
            })
            .collect()
    }

    async fn execute(&self, call: ToolCall<'_>, _: &dyn OperationControl) -> ToolExecution {
        let scope = SCOPES
            .into_iter()
            .find(|(name, _)| *name == call.name)
            .expect("a scoped tool")
            .1;
        ToolExecution::completed(ToolResult {
            content: "live text".into(),
            persisted: Some(PersistedOverride {
                text: "stored override".into(),
                scope,
            }),
            ..ToolResult::default()
        })
    }
}

struct ReplaceAfterTool;

#[async_trait::async_trait]
impl Hooks for ReplaceAfterTool {
    fn handles(&self, event: &str) -> bool {
        event == "after_tool"
    }

    async fn run(
        &self,
        _: &str,
        _: serde_json::Value,
        _: &dyn OperationControl,
    ) -> Result<HookResponse, String> {
        Ok(HookResponse {
            content: Some(HOOK_TEXT.into()),
            ..HookResponse::default()
        })
    }
}

#[tokio::test]
async fn an_after_tool_replacement_is_the_whole_result_for_every_content_scope() {
    for (tool, _) in SCOPES {
        let mut options = options();
        options.hooks = Some(Arc::new(ReplaceAfterTool));
        let agent = Agent::new(
            FakeProvider::new(vec![
                Turn::named_tool_call(tool, "call-1", "{}"),
                Turn::text("done"),
                Turn::text("later turn"),
            ]),
            ScopedTools,
            MemorySession::new(),
            options,
        );
        let mut events = Vec::new();
        let cancel = CancellationToken::new();
        agent
            .run("begin", &mut |event| events.push(event), &cancel)
            .await
            .unwrap();
        agent.run("again", &mut |_| {}, &cancel).await.unwrap();

        let tool_text = |request: &Request| -> Vec<String> {
            request
                .messages
                .iter()
                .filter(|message| message.role == Role::Tool)
                .flat_map(|message| &message.blocks)
                .map(|block| block.text.clone())
                .collect()
        };
        let requests = agent.provider().normal_requests();
        assert_eq!(requests.len(), 3, "{tool}");
        for request in &requests[1..] {
            assert_eq!(tool_text(request), [HOOK_TEXT], "{tool}");
        }
        let stored: Vec<_> = agent
            .session()
            .messages()
            .into_iter()
            .filter(|message| message.role == Role::Tool)
            .flat_map(|message| message.blocks)
            .map(|block| block.text)
            .collect();
        assert_eq!(stored, [HOOK_TEXT], "{tool}");
        assert!(
            events.iter().any(|event| matches!(
                event,
                Event::ToolCallFinished { result, .. }
                    if result.content == HOOK_TEXT && result.persisted.is_none()
            )),
            "{tool}"
        );
    }
}
