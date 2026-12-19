//! Unit tests for the `Tool` trait defaults, `empty_as_none`,
//! `preflight_error` and the `testutil` runners.

use super::testutil::{raw, run, run_cancelled};
use super::*;
use otto_core::approval::{
    ApplicationState, Authority, BatchControl, Kind, Request, Scope, State, Subject,
};
use otto_core::model::{
    EffectCertainty, OperationDisposition, OperationId, OperationOutcome, RetrySafety,
};

/// A fake tool that overrides only `definition`, `approval_spec` and
/// `execute`. `execute` reports the arguments it received and whether the
/// token was cancelled, so a caller can tell which call reached it.
struct EchoTool;

#[async_trait::async_trait]
impl Tool for EchoTool {
    fn definition(&self) -> ToolDefinition {
        definition(
            "echo",
            "Echoes its arguments",
            serde_json::json!({"type": "object"}),
        )
    }

    fn retry_safety(&self) -> RetrySafety {
        RetrySafety::NonIdempotent
    }

    fn approval_spec(&self, arguments: &RawValue) -> Result<Option<ApprovalSpec>, ToolResult> {
        if arguments.get() == "{}" {
            return Err(error_result("empty arguments"));
        }
        Ok(Some(ApprovalSpec {
            version: "1".to_owned(),
            source: "echo".to_owned(),
            authority: Authority::Bounded,
            title: "Echo".to_owned(),
            reason: "test reason".to_owned(),
            details: arguments.get().to_owned(),
            persistent: false,
        }))
    }

    async fn execute(&self, arguments: &RawValue, cancel: &CancellationToken) -> ToolResult {
        text_result(format!(
            "arguments={} cancelled={}",
            arguments.get(),
            cancel.is_cancelled()
        ))
    }
}

fn approval_request() -> Request {
    Request {
        options: Vec::new(),
        schema_version: 1,
        id: "request-1".into(),
        revision: 1,
        kind: Kind::Authorization,
        authority: Authority::Bounded,
        scope: Scope {
            workspace: "/example/workspace".into(),
            session_id: "session-1".into(),
            task_id: String::new(),
            run_id: String::new(),
        },
        presentation_origin: String::new(),
        subject: Subject {
            tool_call_id: "call-1".into(),
            source: "echo".into(),
            id: "op".into(),
            version: "1".into(),
            details: "details".into(),
        },
        title: "Echo".into(),
        reason: "test reason".into(),
        persistent: false,
        blocking: true,
        created_at: 1,
        expires_at: None,
        state: State::Pending,
        decision: None,
        application: ApplicationState::NotStarted,
        application_error: String::new(),
        review: None,
    }
}

#[tokio::test]
async fn the_default_async_approval_spec_returns_the_synchronous_spec() {
    let arguments = raw(r#"{"text":"hi"}"#);
    let spec = EchoTool
        .approval_spec_async(&arguments, &CancellationToken::new())
        .await
        .unwrap_or_else(|_| panic!("the spec should be built"))
        .expect("the tool requests approval");
    assert_eq!(spec.version, "1");
    assert_eq!(spec.source, "echo");
    assert_eq!(spec.authority, Authority::Bounded);
    assert_eq!(spec.title, "Echo");
    assert_eq!(spec.reason, "test reason");
    assert_eq!(spec.details, r#"{"text":"hi"}"#);
    assert!(!spec.persistent);

    let refused = EchoTool
        .approval_spec_async(&raw("{}"), &CancellationToken::new())
        .await;
    match refused {
        Err(result) => assert_eq!(result, ToolResult::error("empty arguments")),
        Ok(_) => panic!("the synchronous refusal should be returned"),
    }
}

#[tokio::test]
async fn the_default_execute_approved_runs_the_call_arguments() {
    let arguments = raw(r#"{"text":"approved"}"#);
    let operation = OperationId::new("echo-operation").unwrap();
    let call = otto_core::tool::ToolCall {
        tool_call_id: "call-1",
        operation_id: &operation,
        name: "echo",
        arguments: &arguments,
        attempt: 1,
    };
    let result = EchoTool
        .execute_approved(call, &CancellationToken::new(), &approval_request())
        .await;
    assert_eq!(
        result,
        text_result(r#"arguments={"text":"approved"} cancelled=false"#)
    );
}

#[test]
fn a_tool_by_default_neither_yields_the_turn_nor_requests_a_replan() {
    assert!(!EchoTool.yields_turn());
    assert_eq!(EchoTool.batch_control(), BatchControl::Continue);
}

#[derive(Debug, serde::Deserialize)]
struct ListArguments {
    #[serde(default, deserialize_with = "empty_as_none")]
    items: Option<Vec<u32>>,
}

fn list_items(json: &str) -> Option<Vec<u32>> {
    serde_json::from_str::<ListArguments>(json)
        .expect("test JSON matches the schema")
        .items
}

#[test]
fn empty_as_none_reads_an_empty_list_as_absent_and_keeps_a_non_empty_list() {
    assert_eq!(list_items(r#"{"items":[1,2]}"#), Some(vec![1, 2]));
    assert_eq!(list_items(r#"{"items":[7]}"#), Some(vec![7]));
    assert_eq!(list_items(r#"{"items":[]}"#), None);
    assert_eq!(list_items(r#"{"items":null}"#), None);
    assert_eq!(list_items("{}"), None);
}

#[test]
fn preflight_error_is_an_error_whose_effect_did_not_start() {
    assert_eq!(
        preflight_error("bad path"),
        ToolResult {
            content: "bad path".to_owned(),
            persisted: None,
            is_error: true,
            outcome_override: Some(OperationOutcome {
                disposition: OperationDisposition::Error,
                effect_certainty: EffectCertainty::NotStarted,
                stop_reason: None,
            }),
        }
    );
}

#[tokio::test]
async fn testutil_run_passes_the_arguments_and_a_live_token() {
    assert_eq!(
        run(&EchoTool, r#"{"a":1}"#).await,
        text_result(r#"arguments={"a":1} cancelled=false"#)
    );
}

#[tokio::test]
async fn testutil_run_cancelled_passes_the_arguments_and_a_cancelled_token() {
    assert_eq!(
        run_cancelled(&EchoTool, r#"{"a":1}"#).await,
        text_result(r#"arguments={"a":1} cancelled=true"#)
    );
}
