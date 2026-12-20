//! The child's transcript handle (`SharedTranscript`) and its tool view
//! (`ChildTools`): delegation to the shared transcript, `agent_report`
//! failures, retry safety, batch control and the approval tools.

use super::*;
use otto_core::approval::{Authority, BatchControl, Kind, Scope, Subject};
use otto_core::model::{
    EffectCertainty, OperationDisposition, OperationId, OperationOutcome, RetrySafety,
};
use otto_core::remote_compaction::RemoteCompaction;
use otto_transcript::OperationFact;

fn shared_over_memory() -> (SharedTranscript, Arc<MemorySession>) {
    let inner = Arc::new(MemorySession::with_session_id("child-session-7".into()));
    (SharedTranscript(Arc::clone(&inner) as Transcript), inner)
}

#[test]
fn shared_transcript_reports_the_inner_session_id() {
    let (shared, _) = shared_over_memory();
    assert_eq!(shared.session_id(), Some("child-session-7".to_string()));
}

#[tokio::test]
async fn shared_transcript_delegates_remote_compaction_to_the_inner_session() {
    let (shared, inner) = shared_over_memory();
    let message = user_message("u1", "before the checkpoint");
    shared.append(message.clone()).await.expect("append");
    // Without a remote checkpoint the projection is every model message.
    assert_eq!(shared.post_remote_compaction_messages(), vec![message]);
    assert_eq!(shared.remote_compaction(), None);

    let invalid = RemoteCompaction {
        provider: "openai".into(),
        id: "cmp_1".into(),
        encrypted_content: String::new(),
    };
    let error = shared
        .append_remote_compaction(invalid)
        .await
        .expect_err("the inner session rejects empty encrypted content");
    assert!(
        error
            .to_string()
            .contains("encrypted content must not be empty"),
        "{error}"
    );
    assert_eq!(inner.remote_compaction(), None);

    let checkpoint = RemoteCompaction {
        provider: "openai".into(),
        id: "cmp_1".into(),
        encrypted_content: "opaque".into(),
    };
    shared
        .append_remote_compaction(checkpoint.clone())
        .await
        .expect("append checkpoint");
    assert_eq!(inner.remote_compaction(), Some(checkpoint.clone()));
    assert_eq!(shared.remote_compaction(), Some(checkpoint));
    assert_eq!(
        shared.post_remote_compaction_messages(),
        Vec::<Message>::new()
    );
}

#[tokio::test]
async fn shared_transcript_delegates_operation_history_to_the_inner_session() {
    let (shared, inner) = shared_over_memory();
    let fact = OperationFact::attempt(
        OperationId::new("op_1").expect("operation id"),
        1,
        "call-1",
        "read",
    );
    inner
        .append_operation_fact(fact.clone())
        .await
        .expect("append fact");
    assert_eq!(shared.operation_history(), vec![fact]);
}

#[tokio::test]
async fn shared_transcript_delegates_goal_compare_and_set_to_the_inner_session() {
    let (shared, inner) = shared_over_memory();
    let goal = otto_core::goal::Goal::draft("ship the release".into());
    assert_eq!(shared.goal(), None);

    assert!(
        shared
            .compare_and_set_goal(None, &goal)
            .await
            .expect("set goal"),
        "no goal was active, so the first write applies"
    );
    assert_eq!(inner.goal(), Some(goal.clone()));
    assert_eq!(shared.goal(), Some(goal.clone()));

    let other = otto_core::goal::Goal::draft("another objective".into());
    assert!(
        !shared
            .compare_and_set_goal(None, &other)
            .await
            .expect("compare goal"),
        "a goal is active, so expecting none fails"
    );
    assert_eq!(shared.goal(), Some(goal));
}

/// A parent inbox whose persistence hook fails with `error`.
fn failing_inbox(error: fn() -> otto_core::mailbox::PersistError) -> Arc<dyn Mailbox> {
    let inbox = Arc::new(Inbox::default());
    inbox.set_persist(Box::new(move |_| Err(error())));
    inbox
}

fn empty_registry() -> Arc<Registry> {
    Arc::new(Registry::new(Vec::new()).expect("registry"))
}

#[tokio::test]
async fn agent_report_with_unknown_commit_status_says_the_report_may_still_arrive() {
    let tools = child_tools(
        empty_registry(),
        WriteAccess::Workspace,
        failing_inbox(|| otto_core::mailbox::PersistError::unknown("directory sync")),
    );
    let execution =
        execute_child(&tools, "agent_report", r#"{"message":"blocked on review"}"#).await;
    assert!(execution.result.is_error);
    assert_eq!(
        execution.result.content,
        "report save status unknown; it may reach the parent: mailbox persistence failed: \
         commit status unknown: directory sync"
    );
}

#[tokio::test]
async fn agent_report_that_definitely_failed_to_save_says_it_was_not_sent() {
    let tools = child_tools(
        empty_registry(),
        WriteAccess::Workspace,
        failing_inbox(|| otto_core::mailbox::PersistError::before("disk full")),
    );
    let execution =
        execute_child(&tools, "agent_report", r#"{"message":"blocked on review"}"#).await;
    assert!(execution.result.is_error);
    assert_eq!(
        execution.result.content,
        "report not sent: mailbox persistence failed: before commit: disk full"
    );
}

/// A tool that declares read-only retry safety and asks for a new provider
/// step after it runs, unlike the trait defaults.
struct ReplanningReader;

#[async_trait::async_trait]
impl Tool for ReplanningReader {
    fn definition(&self) -> ToolDefinition {
        otto_tool::definition(
            "replanning_reader",
            "test tool with non-default retry safety and batch control",
            serde_json::json!({"type": "object", "additionalProperties": false, "properties": {}}),
        )
    }

    fn retry_safety(&self) -> RetrySafety {
        RetrySafety::ReadOnly
    }

    fn batch_control(&self) -> BatchControl {
        BatchControl::Replan
    }

    async fn execute(&self, _arguments: &RawValue, _cancel: &CancellationToken) -> ToolResult {
        text_result("read")
    }
}

fn replanning_tools(allowed: Option<BTreeSet<String>>) -> ChildTools {
    let registry = Arc::new(
        Registry::new(vec![
            Box::new(ReplanningReader) as Box<dyn Tool + Send + Sync>
        ])
        .expect("registry"),
    );
    let mut tools = child_tools(registry, WriteAccess::Workspace, Arc::new(Inbox::default()));
    tools.allowed = allowed;
    tools
}

#[test]
fn retry_safety_comes_from_the_child_tool_and_agent_report_is_non_idempotent() {
    let tools = replanning_tools(None);
    assert_eq!(
        tools.retry_safety("replanning_reader"),
        RetrySafety::ReadOnly
    );
    assert_eq!(
        tools.retry_safety("agent_report"),
        RetrySafety::NonIdempotent
    );
    assert_eq!(tools.retry_safety("session_info"), RetrySafety::ReadOnly);

    let narrowed = replanning_tools(Some(BTreeSet::from(["read".to_string()])));
    assert_eq!(
        narrowed.retry_safety("replanning_reader"),
        RetrySafety::NonIdempotent,
        "a tool outside the allowlist is never retried"
    );
    assert_eq!(
        narrowed.retry_safety("agent_report"),
        RetrySafety::NonIdempotent
    );
}

#[test]
fn batch_control_comes_from_the_child_tool() {
    let tools = replanning_tools(None);
    let execution = ToolExecution {
        result: text_result("read"),
        outcome: OperationOutcome {
            disposition: OperationDisposition::Succeeded,
            effect_certainty: EffectCertainty::Completed,
            stop_reason: None,
        },
    };
    assert_eq!(
        tools.batch_control("replanning_reader", &execution),
        BatchControl::Replan
    );
    assert_eq!(
        tools.batch_control("unknown_tool", &execution),
        BatchControl::Continue
    );
}

const WORKSPACE: &str = "/workspace/demo";
const PARENT_SESSION: &str = "parent-session";

fn scope(task_id: &str) -> Scope {
    Scope {
        workspace: WORKSPACE.into(),
        session_id: PARENT_SESSION.into(),
        task_id: task_id.into(),
        run_id: String::new(),
    }
}

fn create_request(service: &otto_approval::Service, task_id: &str) -> String {
    service
        .create(otto_approval::Proposal {
            kind: Kind::Authorization,
            authority: Authority::Boundary,
            scope: scope(task_id),
            subject: Subject {
                tool_call_id: "call".into(),
                source: "bash".into(),
                id: format!("subject-{task_id}"),
                version: "v1".into(),
                details: "exact call".into(),
            },
            title: "Run fixture".into(),
            reason: "Exact requested command".into(),
            persistent: false,
            blocking: true,
            expires_at: None,
        })
        .expect("create approval")
        .id
}

/// Child tools for task `t1` over a registry bound to `service` with the
/// parent session's scope.
fn approval_tools(service: &Arc<otto_approval::Service>) -> ChildTools {
    let registry = Registry::new(Vec::new())
        .expect("registry")
        .with_approval(Arc::clone(service), scope(""));
    child_tools(
        Arc::new(registry),
        WriteAccess::Workspace,
        Arc::new(Inbox::default()),
    )
}

#[tokio::test]
async fn approval_pending_lists_only_the_child_tasks_requests() {
    let service = Arc::new(otto_approval::Service::in_memory().expect("approval service"));
    let own = create_request(&service, "t1");
    create_request(&service, "t2");
    let tools = approval_tools(&service);

    let execution = execute_child(&tools, "approval_pending", "{}").await;
    assert!(!execution.result.is_error, "{}", execution.result.content);
    let listed: Vec<serde_json::Value> =
        serde_json::from_str(&execution.result.content).expect("a JSON list of requests");
    assert_eq!(listed.len(), 1, "{listed:?}");
    assert_eq!(listed[0]["id"], own.as_str());
    assert_eq!(listed[0]["scope"]["task_id"], "t1");
}

#[tokio::test]
async fn approval_revoke_withdraws_the_child_tasks_request() {
    let service = Arc::new(otto_approval::Service::in_memory().expect("approval service"));
    let own = create_request(&service, "t1");
    let tools = approval_tools(&service);

    let arguments = serde_json::json!({ "id": own }).to_string();
    let execution = execute_child(&tools, "approval_revoke", &arguments).await;
    assert!(!execution.result.is_error, "{}", execution.result.content);
    assert_eq!(execution.result.content, "Approval withdrawn.");

    let listed = execute_child(&tools, "approval_pending", "{}").await;
    assert_eq!(listed.result.content, "[]");
}
