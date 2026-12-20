//! Session-scoped approval controls: the tools that let the model query, withdraw
//! or queue behind the pending approval of its own session.
use otto_core::model::ToolDefinition;
use otto_core::tool::ToolResult;
use otto_shell_tool::bash::BashApprovals;
use otto_tool::{Tool, definition, error_result, text_result};
use serde::Deserialize;
use serde_json::{json, value::RawValue};
use std::sync::Arc;
use tokio_util::sync::CancellationToken;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EmptyArgs {}

pub struct Approvals {
    pub session: String,
    pub approvals: Arc<BashApprovals>,
    pub revoke: bool,
    pub expected_id: Option<String>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RevokeArgs {
    id: String,
}

pub fn approval_definition(revoke: bool) -> ToolDefinition {
    if revoke {
        definition(
            "approval_revoke",
            "Withdraw an unapproved Bash or persistent read-access request in this \
                session by exact ID. Use when the user asks to cancel a pending \
                approval or when your request is no longer needed. Cannot approve, undo \
                execution, or remove permanent grants.",
            json!({"type":"object","additionalProperties":false,"properties":{"id":{"type":"string"}},"required":["id"]}),
        )
    } else {
        definition(
            "approval_pending",
            "Query the current session's unapproved Bash or persistent read-access request. Returns null if none is pending.",
            json!({"type":"object","additionalProperties":false,"properties":{},"required":[]}),
        )
    }
}

#[async_trait::async_trait]
impl Tool for Approvals {
    fn retry_safety(&self) -> otto_core::model::RetrySafety {
        if self.revoke {
            otto_tool::approval::APPROVAL_REVOKE_RETRY.1
        } else {
            otto_tool::approval::APPROVAL_PENDING_RETRY.1
        }
    }

    fn definition(&self) -> ToolDefinition {
        approval_definition(self.revoke)
    }

    async fn execute(&self, arguments: &RawValue, cancel: &CancellationToken) -> ToolResult {
        if cancel.is_cancelled() {
            return error_result(otto_tool::CONTEXT_CANCELED);
        }
        if self.revoke {
            let args: RevokeArgs = match serde_json::from_str(arguments.get()) {
                Ok(args) => args,
                Err(e) => return error_result(e),
            };
            if self.expected_id.as_ref().is_some_and(|id| id != &args.id) {
                return error_result("request is outside this approval dialogue");
            }
            let _decision = tokio::select! {
                guard = self.approvals.decision.lock() => guard,
                () = cancel.cancelled() => return error_result(otto_tool::CONTEXT_CANCELED),
            };
            if cancel.is_cancelled() {
                return error_result(otto_tool::CONTEXT_CANCELED);
            }
            match self.approvals.revoke(&self.session, &args.id) {
                Ok(()) => text_result(format!(
                    "Approval {} withdrawn. Its command was not run.",
                    args.id
                )),
                Err(e) => error_result(e),
            }
        } else {
            if serde_json::from_str::<EmptyArgs>(arguments.get()).is_err() {
                return error_result("approval_pending takes no arguments");
            }
            text_result(
                self.approvals
                    .pending(&self.session)
                    .filter(|(id, _, _)| {
                        self.expected_id
                            .as_ref()
                            .is_none_or(|expected| expected == id)
                    })
                    .map_or_else(
                        || "null".to_string(),
                        |(id, command, read_path)| {
                            json!({"id":id,"command":command,"read_path":read_path}).to_string()
                        },
                    ),
            )
        }
    }
}

pub fn controls(session: &str, approvals: &Arc<BashApprovals>) -> Vec<Box<dyn Tool + Send + Sync>> {
    [false, true]
        .into_iter()
        .map(|revoke| {
            Box::new(Approvals {
                session: session.to_owned(),
                approvals: Arc::clone(approvals),
                revoke,
                expected_id: None,
            }) as Box<dyn Tool + Send + Sync>
        })
        .collect()
}

/// Explicitly marks a non-approval task for the frontend's existing queue.
pub struct Queue(pub Arc<std::sync::atomic::AtomicBool>);
pub(crate) const APPROVAL_QUEUE_RETRY: (&str, otto_core::model::RetrySafety) = (
    "approval_queue",
    otto_core::model::RetrySafety::NonIdempotent,
);

#[async_trait::async_trait]
impl Tool for Queue {
    fn retry_safety(&self) -> otto_core::model::RetrySafety {
        APPROVAL_QUEUE_RETRY.1
    }

    fn definition(&self) -> ToolDefinition {
        definition(
            "approval_queue",
            "Mark the user's message as an ordinary task to queue until the pending \
                approval is resolved. Use for requests unrelated to explaining, \
                querying, or withdrawing the approval. Does not resolve the approval.",
            json!({"type":"object","additionalProperties":false,"properties":{},"required":[]}),
        )
    }
    async fn execute(&self, arguments: &RawValue, cancel: &CancellationToken) -> ToolResult {
        if cancel.is_cancelled() {
            return error_result(otto_tool::CONTEXT_CANCELED);
        }
        if serde_json::from_str::<EmptyArgs>(arguments.get()).is_err() {
            return error_result("approval_queue takes no arguments");
        }
        self.0.store(true, std::sync::atomic::Ordering::SeqCst);
        text_result("This message will be queued behind the pending approval.")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use otto_tool::testutil::run;

    #[tokio::test]
    async fn revoke_is_session_and_id_scoped_and_wakes_the_waiter() {
        let workspace = tempfile::tempdir().unwrap();
        let sessions = tempfile::tempdir().unwrap();
        let (controller, approvals, reloads) =
            crate::controller_with_approvals(workspace.path(), sessions.path()).await;
        let sid = controller.info().session_id;
        let old = approvals.request(&sid, "old command");
        let current = approvals.request_read_path(&sid, "cat fixture", "/fixture");
        let tool = Approvals {
            session: sid.clone(),
            approvals: Arc::clone(&approvals),
            revoke: true,
            expected_id: None,
        };
        assert!(run(&tool, &json!({"id":old}).to_string()).await.is_error);
        let foreign = approvals.request("another-session", "foreign command");
        assert!(
            run(&tool, &json!({"id":foreign}).to_string())
                .await
                .is_error
        );
        let bound = Approvals {
            session: sid.clone(),
            approvals: Arc::clone(&approvals),
            revoke: true,
            expected_id: Some(old.clone()),
        };
        assert!(
            run(&bound, &json!({"id":current}).to_string())
                .await
                .is_error
        );
        assert_eq!(
            run(
                &Approvals {
                    session: sid.clone(),
                    approvals: Arc::clone(&approvals),
                    revoke: false,
                    expected_id: Some(old.clone()),
                },
                "{}",
            )
            .await
            .content,
            "null",
            "a dialogue tied to a replaced request cannot inspect its replacement"
        );
        let waiter = approvals.withdrawn(&sid, &current);
        let arguments = json!({"id":current}).to_string();
        let (_, result) = tokio::join!(waiter, run(&tool, &arguments));
        assert!(!result.is_error);
        assert_eq!(approvals.pending_count(&sid), 0);
        assert_eq!(approvals.pending_count("another-session"), 1);
        assert_eq!(
            *reloads.lock().unwrap(),
            0,
            "withdrawal never grants read access"
        );
        assert!(
            run(&tool, &json!({"id":current}).to_string())
                .await
                .is_error
        );
        let granted = approvals.request(&sid, "granted command");
        approvals.approve(&sid, &granted).unwrap();
        assert!(
            run(&tool, &json!({"id":granted}).to_string())
                .await
                .is_error
        );
        assert!(approvals.take(&sid, "granted command"));

        let reserved = approvals.request(&sid, "reserved command");
        approvals.reserve(&sid, &reserved).unwrap();
        assert!(
            run(&tool, &json!({"id":reserved}).to_string())
                .await
                .is_error
        );
        approvals.approve(&sid, &reserved).unwrap();
        assert!(approvals.take(&sid, "reserved command"));
    }

    #[tokio::test]
    async fn canceled_controls_cannot_read_queue_or_revoke() {
        let workspace = tempfile::tempdir().unwrap();
        let sessions = tempfile::tempdir().unwrap();
        let (controller, approvals, _) =
            crate::controller_with_approvals(workspace.path(), sessions.path()).await;
        let sid = controller.info().session_id;
        let id = approvals.request(&sid, "fixture command");
        let pending = Approvals {
            session: sid.clone(),
            approvals: Arc::clone(&approvals),
            revoke: false,
            expected_id: None,
        };
        assert!(
            otto_tool::testutil::run_cancelled(&pending, "{}")
                .await
                .is_error
        );
        let revoke = Approvals {
            session: sid.clone(),
            approvals: Arc::clone(&approvals),
            revoke: true,
            expected_id: Some(id.clone()),
        };
        assert!(
            otto_tool::testutil::run_cancelled(&revoke, &json!({"id":id}).to_string())
                .await
                .is_error
        );
        let queued = Queue(Arc::new(std::sync::atomic::AtomicBool::new(false)));
        assert!(
            otto_tool::testutil::run_cancelled(&queued, "{}")
                .await
                .is_error
        );
        assert!(approvals.pending(&sid).is_some());
    }

    #[tokio::test]
    async fn approval_mutex_keeps_withdrawal_out_of_a_configuration_write() {
        let workspace = tempfile::tempdir().unwrap();
        let sessions = tempfile::tempdir().unwrap();
        let (controller, approvals, _) =
            crate::controller_with_approvals(workspace.path(), sessions.path()).await;
        let sid = controller.info().session_id;
        let id = approvals.request(&sid, "fixture command");
        let tool = Approvals {
            session: sid.clone(),
            approvals: Arc::clone(&approvals),
            revoke: true,
            expected_id: None,
        };
        let guard = approvals.decision.lock().await;
        let arguments = json!({"id":id}).to_string();
        let call = run(&tool, &arguments);
        tokio::pin!(call);
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(10), &mut call)
                .await
                .is_err()
        );
        approvals.approve(&sid, &id).unwrap();
        drop(guard);
        assert!(call.await.is_error);
        assert!(approvals.take(&sid, "fixture command"));
    }

    #[tokio::test]
    async fn cancellation_while_waiting_for_decision_lock_cannot_revoke() {
        let workspace = tempfile::tempdir().unwrap();
        let sessions = tempfile::tempdir().unwrap();
        let (controller, approvals, _) =
            crate::controller_with_approvals(workspace.path(), sessions.path()).await;
        let sid = controller.info().session_id;
        let id = approvals.request(&sid, "fixture command");
        let tool = Approvals {
            session: sid.clone(),
            approvals: Arc::clone(&approvals),
            revoke: true,
            expected_id: Some(id.clone()),
        };
        let held = approvals.decision.lock().await;
        let cancel = CancellationToken::new();
        let arguments = otto_tool::testutil::raw(&json!({"id":id}).to_string());
        let call = tool.execute(&arguments, &cancel);
        tokio::pin!(call);
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(10), &mut call)
                .await
                .is_err()
        );
        cancel.cancel();
        drop(held);
        assert!(call.await.is_error);
        assert!(approvals.pending(&sid).is_some());
    }

    #[tokio::test]
    async fn controls_are_the_pending_query_and_the_revoke_of_the_session() {
        let workspace = tempfile::tempdir().unwrap();
        let sessions = tempfile::tempdir().unwrap();
        let (controller, approvals, _) =
            crate::controller_with_approvals(workspace.path(), sessions.path()).await;
        let sid = controller.info().session_id;
        let id = approvals.request(&sid, "fixture command");
        let tools = controls(&sid, &approvals);
        let names: Vec<String> = tools.iter().map(|tool| tool.definition().name).collect();
        assert_eq!(names, ["approval_pending", "approval_revoke"]);
        let pending = run(tools[0].as_ref(), "{}").await;
        assert!(!pending.is_error);
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&pending.content).unwrap(),
            json!({"id": id, "command": "fixture command", "read_path": ""})
        );
        let revoked = run(tools[1].as_ref(), &json!({"id": id}).to_string()).await;
        assert!(!revoked.is_error);
        assert_eq!(
            revoked.content,
            format!("Approval {id} withdrawn. Its command was not run.")
        );
        assert!(approvals.pending(&sid).is_none());
    }
}
