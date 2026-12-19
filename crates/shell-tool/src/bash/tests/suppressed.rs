//! Tests for the outcome classification of calls whose result text is
//! suppressed because no collision-safe redaction marker exists.

use super::*;
use otto_core::model::{
    EffectCertainty, OperationDisposition, OperationOutcome, OperationStopReason,
};

/// A tool whose redaction set exceeds the exact-redaction capability: one
/// value is longer than `MAX_DYNAMIC_VALUE_BYTES`.
fn suppressed_tool(workspace: &Workspace, executor: Arc<FakeExecutor>) -> BashTool {
    let secret = format!("{}z", "a".repeat(1 << 20));
    let tool = bash(workspace, executor, &[], 1024, &[&secret]);
    assert!(!tool.dynamic_content);
    tool
}

fn cancelled_unknown() -> OperationOutcome {
    OperationOutcome {
        disposition: OperationDisposition::Cancelled,
        effect_certainty: EffectCertainty::Unknown,
        stop_reason: Some(OperationStopReason::UserCancellation),
    }
}

#[tokio::test(start_paused = true)]
async fn a_suppressed_call_that_times_out_reports_the_deadline() {
    let (_dir, workspace) = temp_workspace();
    let executor = Arc::new(FakeExecutor::behaving(Box::new(|_, _, cancel| {
        Box::pin(async move {
            cancel.cancelled().await;
            (ExitStatus::default(), Err(Error::Cancelled))
        })
    })));
    let tool = suppressed_tool(&workspace, executor.clone());
    let result = run(&tool, "wait").await;
    assert_eq!(result.content, "");
    assert!(!result.is_error);
    assert_eq!(
        outcome(&result),
        &OperationOutcome {
            disposition: OperationDisposition::DeadlineExceeded,
            effect_certainty: EffectCertainty::Unknown,
            stop_reason: Some(OperationStopReason::Deadline),
        }
    );
    assert_eq!(executor.calls(), 1);
}

/// The module contract: a parent cancellation observed together with the
/// timeout wins.
#[tokio::test(start_paused = true)]
async fn a_suppressed_call_cancelled_by_the_parent_at_the_timeout_reports_cancellation() {
    let (_dir, workspace) = temp_workspace();
    let parent = CancellationToken::new();
    let trigger = parent.clone();
    let executor = Arc::new(FakeExecutor::behaving(Box::new(move |_, _, cancel| {
        let trigger = trigger.clone();
        Box::pin(async move {
            // The child token is cancelled by the timeout; the parent is
            // cancelled before the executor returns.
            cancel.cancelled().await;
            trigger.cancel();
            (ExitStatus::default(), Err(Error::Cancelled))
        })
    })));
    let tool = suppressed_tool(&workspace, executor);
    let result = tool.execute(&raw(r#"{"command":"wait"}"#), &parent).await;
    assert_eq!(result.content, "");
    assert!(!result.is_error);
    assert_eq!(outcome(&result), &cancelled_unknown());
}

#[tokio::test]
async fn a_suppressed_call_the_executor_reports_cancelled_without_a_timeout_is_cancelled() {
    let (_dir, workspace) = temp_workspace();
    let executor = Arc::new(FakeExecutor::behaving(Box::new(|_, _, _| {
        Box::pin(async move { (ExitStatus::default(), Err(Error::Cancelled)) })
    })));
    let tool = suppressed_tool(&workspace, executor);
    let result = run(&tool, "true").await;
    assert_eq!(result.content, "");
    assert!(!result.is_error);
    assert_eq!(outcome(&result), &cancelled_unknown());
}

#[tokio::test]
async fn a_suppressed_call_with_an_executor_failure_is_an_empty_error() {
    let (_dir, workspace) = temp_workspace();
    let executor = Arc::new(FakeExecutor {
        error: Some(Error::ChildWait),
        ..FakeExecutor::default()
    });
    let tool = suppressed_tool(&workspace, executor);
    let result = run(&tool, "true").await;
    assert_eq!(result.content, "");
    assert!(result.is_error);
    assert_eq!(
        outcome(&result),
        &OperationOutcome {
            disposition: OperationDisposition::Error,
            effect_certainty: EffectCertainty::Unknown,
            stop_reason: None,
        }
    );
}
