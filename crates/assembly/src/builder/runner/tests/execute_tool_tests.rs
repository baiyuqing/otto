//! The deadline of a workflow tool call on a built runner across an approval
//! wait: without a timeout, `execute_tool` bounds the call by 24 hours, so a
//! call approved after more than one hour still runs, and an explicit
//! one-hour timeout refuses it.

use super::*;
use otto_approval::Actor;
use otto_core::approval::{ApplicationState, State};
use otto_core::model::{EffectCertainty, OperationDisposition, OperationOutcome};
use otto_core::tool::ToolExecution;
use otto_subagent::doubles::raw;

const SESSION_ID: &str = "deadline-session";
/// The approval wait the test simulates on the paused tokio clock: more than
/// one hour plus 24 seconds and less than 24 hours.
const APPROVAL_WAIT: Duration = Duration::from_secs(3700);
/// The `schedule` tool's refusal when the call has no chat, terminal or web
/// UI origin. A workflow tool call has none, so the tool returns it once it
/// is dispatched.
const NO_ORIGIN: &str = "scheduled delivery is unavailable in this conversation: it has no chat, \
    terminal or web UI origin to deliver to (scheduled runs, sub-agents and editor ACP clients \
    cannot create items)";

/// Runs a `schedule` call with `timeout` on a built runner. A prompt makes it
/// need a durable human approval, which this function grants after 3700 s on
/// the paused tokio clock. Returns the call's execution and the approval as
/// stored afterwards.
async fn approve_after_wait(
    timeout: Option<Duration>,
) -> (ToolExecution, otto_core::approval::Request) {
    let dir = tempfile::tempdir().expect("temp dir");
    let builder = crate::fixtures::builder(dir.path(), &dir.path().join("sessions"));
    let _provider_guard =
        crate::fixtures::register_provider(builder.home.clone(), FakeProvider::new());
    let session = SharedSession::memory(Header {
        id: SESSION_ID.into(),
        workspace: builder.workspace_path.clone(),
        ..Header::default()
    });
    let runner = builder
        .build_runner(&session, &crate::fixtures::initial_runtime(&builder))
        .await
        .expect("runner");
    let approvals = Arc::clone(&builder.approvals);
    let workspace = builder.workspace_path.clone();
    let arguments = raw(r#"{"prompt":"Summarize the fixture log.","seconds":60}"#);
    let cancel = CancellationToken::new();
    tokio::time::pause();
    let started = tokio::time::Instant::now();

    let decide = async {
        let mut pending = None;
        for _ in 0..10_000 {
            let snapshot = approvals
                .snapshot(&workspace, Some(SESSION_ID))
                .expect("approval snapshot");
            if let Some(request) = snapshot.requests.into_iter().next() {
                pending = Some(request);
                break;
            }
            tokio::task::yield_now().await;
        }
        let request = pending.expect("the schedule call waits for an approval");
        tokio::time::advance(APPROVAL_WAIT).await;
        approvals
            .decide(
                &request.id,
                &request.scope,
                request.revision,
                true,
                "",
                &Actor {
                    identity: "fixture-user".into(),
                    transport: "test".into(),
                },
            )
            .expect("approval decided");
        request.id
    };
    let (result, request_id) = tokio::join!(
        runner.execute_tool("call_schedule", "schedule", &arguments, timeout, &cancel),
        decide
    );
    let (execution, _) = result.expect("the call returns");
    assert!(started.elapsed() >= APPROVAL_WAIT);
    let request = approvals
        .get(&request_id, &workspace, Some(SESSION_ID))
        .expect("approval kept");
    runner.close();
    (execution, request)
}

/// Without a timeout the deadline is 24 hours. The registry checks it again
/// after the 3700 s wait, finds it unexpired, claims the approval and
/// dispatches the tool, which refuses for its own reason.
#[tokio::test]
async fn a_workflow_tool_call_without_a_timeout_runs_after_an_approval_wait_of_over_an_hour() {
    let (execution, request) = approve_after_wait(None).await;

    assert_eq!(execution.result.content, NO_ORIGIN);
    assert!(execution.result.is_error);
    assert_eq!(
        execution.outcome,
        OperationOutcome {
            disposition: OperationDisposition::Error,
            effect_certainty: EffectCertainty::NotStarted,
            stop_reason: None,
        }
    );
    assert_eq!(request.state, State::Approved);
    assert_eq!(request.application, ApplicationState::Failed);
}

/// A one-hour timeout expires during the same wait: the approved call is
/// refused at the deadline check and the approval is never claimed.
#[tokio::test]
async fn a_workflow_tool_call_with_a_one_hour_timeout_is_refused_after_the_same_wait() {
    let (execution, request) = approve_after_wait(Some(Duration::from_secs(3600))).await;

    assert_eq!(execution.result.content, "operation deadline exceeded");
    assert!(execution.result.is_error);
    assert_eq!(
        execution.outcome,
        OperationOutcome {
            disposition: OperationDisposition::DeadlineExceeded,
            effect_certainty: EffectCertainty::NotStarted,
            stop_reason: Some(otto_core::model::OperationStopReason::Deadline),
        }
    );
    assert_eq!(request.state, State::Approved);
    assert_eq!(request.application, ApplicationState::NotStarted);
}
