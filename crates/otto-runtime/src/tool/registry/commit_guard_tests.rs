//! The commit guard of a lease-managed session settles a registry call that
//! it refuses or cannot sync. The guard is in `otto_session::failover` and the
//! registry is here, so these tests sit in `otto-runtime`.

use super::*;
use crate::tool::{Tool, definition, text_result};
use otto_core::model::{
    EffectCertainty, OperationDisposition, OperationId, RetrySafety, ToolDefinition,
};
use otto_core::tool::{ToolCall, ToolResult};
use otto_session::WriterOwnership;
use otto_session::failover::{CommitGuard, LeaseSource};
use otto_session::lease;
use serde_json::value::RawValue;
use std::path::{Path, PathBuf};
use tokio_util::sync::CancellationToken;

struct FakeTool;

#[async_trait::async_trait]
impl Tool for FakeTool {
    fn definition(&self) -> ToolDefinition {
        definition("write", "", serde_json::json!({"type": "object"}))
    }

    async fn execute(&self, _arguments: &RawValue, _cancel: &CancellationToken) -> ToolResult {
        text_result("wrote")
    }
}

#[tokio::test]
async fn sync_failure_settles_the_registry_call_as_unknown() {
    let temp_dir = tempfile::tempdir().unwrap();
    let lease = lease::Lease::for_test(temp_dir.path());
    let source: LeaseSource =
        Arc::new(move || Some(Arc::clone(&lease) as Arc<dyn WriterOwnership>));
    fn failing_sync(_p: &Path) -> std::io::Result<()> {
        Err(std::io::Error::other("disk full"))
    }
    let registry = Registry::new(vec![Box::new(FakeTool)])
        .unwrap()
        .with_guard(Arc::new(CommitGuard::with_sync(
            source,
            PathBuf::from("/workspace"),
            failing_sync,
        )));
    let operation_id: OperationId = serde_json::from_str(r#""op_commit_guard_test""#).unwrap();
    let arguments = RawValue::from_string("{}".to_owned()).unwrap();

    let execution = registry
        .execute(
            ToolCall {
                tool_call_id: "",
                operation_id: &operation_id,
                name: "write",
                arguments: &arguments,
                attempt: 1,
            },
            &CancellationToken::new(),
        )
        .await;

    assert!(execution.result.is_error);
    assert_eq!(execution.outcome.disposition, OperationDisposition::Error);
    assert_eq!(execution.outcome.effect_certainty, EffectCertainty::Unknown);
}

struct ReadOnlyTool;

#[async_trait::async_trait]
impl Tool for ReadOnlyTool {
    fn definition(&self) -> ToolDefinition {
        definition("read", "", serde_json::json!({"type": "object"}))
    }

    fn retry_safety(&self) -> RetrySafety {
        RetrySafety::ReadOnly
    }

    async fn execute(&self, _arguments: &RawValue, _cancel: &CancellationToken) -> ToolResult {
        text_result("contents")
    }
}

#[tokio::test]
async fn the_registry_passes_the_tool_retry_safety_so_a_read_only_call_is_not_synced() {
    let temp_dir = tempfile::tempdir().unwrap();
    let lease = lease::Lease::for_test(temp_dir.path());
    let source: LeaseSource =
        Arc::new(move || Some(Arc::clone(&lease) as Arc<dyn WriterOwnership>));
    fn failing_sync(_p: &Path) -> std::io::Result<()> {
        Err(std::io::Error::other("disk full"))
    }
    let registry = Registry::new(vec![Box::new(ReadOnlyTool)])
        .unwrap()
        .with_guard(Arc::new(CommitGuard::with_sync(
            source,
            PathBuf::from("/workspace"),
            failing_sync,
        )));
    let operation_id: OperationId = serde_json::from_str(r#""op_read_only_test""#).unwrap();
    let arguments = RawValue::from_string("{}".to_owned()).unwrap();

    let execution = registry
        .execute(
            ToolCall {
                tool_call_id: "",
                operation_id: &operation_id,
                name: "read",
                arguments: &arguments,
                attempt: 1,
            },
            &CancellationToken::new(),
        )
        .await;

    assert!(!execution.result.is_error, "{}", execution.result.content);
    assert_eq!(execution.result.content, "contents");
}
