//! Unit tests of the control dialogue tools `task_reply` and `task_steer`:
//! their definitions, their results and the routing choice they record.

use std::time::Duration;

use super::tools::{TaskReply, TaskSteer};
use super::*;
use otto_core::model::{EffectCertainty, ToolDefinition};
use otto_core::operation::OperationControl;
use otto_core::provider::{Provider, ProviderSettlement, Request, StreamSink};
use otto_core::tool::ToolResult;
use otto_tool::Tool;
use otto_tool::testutil::raw;
use tokio_util::sync::CancellationToken;

const NO_EFFECT: &str = "A routing choice was already made; this call had no effect.";
const INACTIVE_GUIDANCE: &str = "the active task has ended or is not accepting guidance";

fn no_arguments_schema() -> serde_json::Value {
    serde_json::json!({"type":"object","additionalProperties":false,"properties":{},"required":[]})
}

fn parameters(definition: &ToolDefinition) -> serde_json::Value {
    serde_json::from_str(definition.parameters.as_ref().expect("schema").get()).expect("schema")
}

async fn call(tool: &dyn Tool, arguments: &str) -> ToolResult {
    tool.execute(&raw(arguments), &CancellationToken::new())
        .await
}

#[test]
fn task_reply_is_defined_as_a_tool_without_arguments() {
    let definition = TaskReply::new(Arc::new(ControlRoute::default())).definition();
    assert_eq!(definition.name, "task_reply");
    assert!(
        definition.description.contains("original user message"),
        "{}",
        definition.description
    );
    assert_eq!(parameters(&definition), no_arguments_schema());
}

#[test]
fn task_steer_is_defined_as_a_tool_without_arguments() {
    let tool = TaskSteer::new(
        Arc::new(TaskControl::default()),
        Arc::new(ControlRoute::default()),
        "s1".into(),
        1,
        "guidance".into(),
        &[],
    );
    let definition = tool.definition();
    assert_eq!(definition.name, "task_steer");
    assert!(
        definition.description.contains("original user message"),
        "{}",
        definition.description
    );
    assert_eq!(parameters(&definition), no_arguments_schema());
}

#[tokio::test]
async fn task_reply_records_the_reply_once() {
    let route = Arc::new(ControlRoute::default());
    let tool = TaskReply::new(Arc::clone(&route));

    assert_eq!(
        call(&tool, r#"{"text":"x"}"#).await,
        ToolResult::error("task_reply accepts no arguments in control dialogue mode")
    );
    assert_eq!(route.route(), None);

    assert_eq!(
        call(&tool, "{}").await,
        ToolResult {
            content: "The original message is informational; answer it without routing new work."
                .into(),
            ..ToolResult::default()
        }
    );
    assert_eq!(route.route(), Some(Route::Replied));

    assert_eq!(
        call(&tool, "{}").await,
        ToolResult {
            content: NO_EFFECT.into(),
            ..ToolResult::default()
        }
    );
    assert_eq!(route.route(), Some(Route::Replied));
}

#[tokio::test]
async fn a_cancelled_task_reply_records_nothing() {
    let route = Arc::new(ControlRoute::default());
    let tool = TaskReply::new(Arc::clone(&route));
    let cancel = CancellationToken::new();
    cancel.cancel();
    assert_eq!(
        tool.execute(&raw("{}"), &cancel).await,
        ToolResult::error(otto_tool::CONTEXT_CANCELED)
    );
    assert_eq!(route.route(), None);
}

#[tokio::test]
async fn task_steer_reports_the_steering_rejection_as_an_error() {
    let control = Arc::new(TaskControl::default());
    let _run = control.begin("s1", "task").unwrap();
    let route = Arc::new(ControlRoute::default());
    let tool = TaskSteer::new(
        Arc::clone(&control),
        Arc::clone(&route),
        "s1".into(),
        1,
        "guidance".into(),
        &[],
    );

    assert_eq!(
        call(&tool, r#"{"text":"x"}"#).await,
        ToolResult::error("task_steer accepts no arguments in control dialogue mode")
    );
    assert_eq!(route.route(), None);

    assert_eq!(
        call(&tool, "{}").await,
        ToolResult::error(INACTIVE_GUIDANCE)
    );
    assert_eq!(route.route(), Some(Route::Failed(INACTIVE_GUIDANCE.into())));

    assert_eq!(
        call(&tool, "{}").await,
        ToolResult {
            content: NO_EFFECT.into(),
            ..ToolResult::default()
        }
    );
}

#[tokio::test]
async fn task_steer_rejects_blank_guidance_before_routing() {
    let control = Arc::new(TaskControl::default());
    let _run = control.begin("s1", "task").unwrap();
    let route = Arc::new(ControlRoute::default());
    let tool = TaskSteer::new(
        control,
        Arc::clone(&route),
        "s1".into(),
        1,
        " \n".into(),
        &[],
    );

    assert_eq!(
        call(&tool, "{}").await,
        ToolResult::error("text must contain non-whitespace characters")
    );
    assert_eq!(route.route(), None);
}

#[tokio::test]
async fn task_steer_after_another_routing_choice_has_no_effect() {
    let control = Arc::new(TaskControl::default());
    let _run = control.begin("s1", "task").unwrap();
    let route = Arc::new(ControlRoute::default());
    assert!(route.queue());
    let tool = TaskSteer::new(
        control,
        Arc::clone(&route),
        "s1".into(),
        1,
        "guidance".into(),
        &[],
    );

    assert_eq!(
        call(&tool, "{}").await,
        ToolResult {
            content: NO_EFFECT.into(),
            ..ToolResult::default()
        }
    );
    assert_eq!(route.route(), Some(Route::Queued));
}

/// Answers only once the turn is cancelled, so the run accepts guidance until
/// the test cancels it.
struct CancelledProvider;

#[async_trait::async_trait]
impl Provider for CancelledProvider {
    async fn complete(
        &self,
        _request: &Request,
        _emit: StreamSink<'_>,
        control: &dyn OperationControl,
    ) -> ProviderSettlement {
        control.cancellation_token().cancelled().await;
        ProviderSettlement::failed(
            otto_core::provider::ProviderError::Cancelled,
            1,
            EffectCertainty::Unknown,
        )
    }
}

/// `task_steer` delivers the original message, redacted, into the active run
/// under the input id of the control route, and records the steer once.
#[tokio::test]
async fn task_steer_queues_redacted_guidance_in_the_active_run() {
    use crate::builder::{Runner, SharedSession};

    let header = otto_transcript::Header {
        id: "steer-session".into(),
        ..otto_transcript::Header::default()
    };
    let runner = Runner::scripted(
        SharedSession::memory(header),
        Arc::new(CancelledProvider),
        Arc::new(otto_subagent::tasks::Tasks::new()),
    );
    let control = runner.task_control();
    let _run = control.begin("steer-session", "the task").unwrap();
    let steering = runner.steering();
    let route = Arc::new(ControlRoute::new(Some("request-7".into()), None));
    let cancel = CancellationToken::new();

    let probe = async {
        let ticket = tokio::time::timeout(Duration::from_secs(30), async {
            loop {
                if let Some(ticket) = steering.ticket() {
                    break ticket;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("the run accepts guidance");
        let tool = TaskSteer::new(
            Arc::clone(&control),
            Arc::clone(&route),
            "steer-session".into(),
            ticket,
            "  read fixture-secret-value now  ".into(),
            &["fixture-secret-value".to_string()],
        );
        let first = call(&tool, "{}").await;
        let second = call(&tool, "{}").await;
        let messages = steering.messages();
        cancel.cancel();
        (first, second, messages)
    };
    let mut sink = |_event| {};
    let (_result, (first, second, messages)) =
        tokio::join!(runner.run("hello", &mut sink, &cancel), probe);

    assert_eq!(
        first,
        ToolResult {
            content: "The original user guidance was accepted for the active task.".into(),
            ..ToolResult::default()
        }
    );
    assert_eq!(
        second,
        ToolResult {
            content: NO_EFFECT.into(),
            ..ToolResult::default()
        }
    );
    assert_eq!(route.route(), Some(Route::Steered));
    assert_eq!(messages.len(), 1, "{messages:?}");
    assert_eq!(messages[0].input_id, "request-7");
    assert_eq!(messages[0].status, otto_agent::steering::Status::Queued);
    assert!(
        messages[0].text.starts_with("read "),
        "{}",
        messages[0].text
    );
    assert!(messages[0].text.ends_with(" now"), "{}", messages[0].text);
    assert!(
        !messages[0].text.contains("fixture-secret-value"),
        "{}",
        messages[0].text
    );
}
