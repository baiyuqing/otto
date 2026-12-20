//! Runner accessors, the parent preview cap, approval activity, the start
//! guard, resume by task name, and the stop reasons of `SharedProvider`.

use super::*;
use otto_approval::Proposal;
use otto_approval::reviewer::{ReviewContext, ReviewProvider};
use otto_core::approval::{Authority, Kind, ReviewAssessment, Scope, Subject};
use otto_core::model::{EffectCertainty, OperationDisposition};

const WORKSPACE: &str = "/workspace/demo";
const PARENT_SESSION: &str = "parent-session";

fn approval_scope(task_id: &str) -> Scope {
    Scope {
        workspace: WORKSPACE.into(),
        session_id: PARENT_SESSION.into(),
        task_id: task_id.into(),
        run_id: String::new(),
    }
}

fn proposal(task_id: &str, id: &str) -> Proposal {
    Proposal {
        kind: Kind::Authorization,
        authority: Authority::Boundary,
        scope: approval_scope(task_id),
        subject: Subject {
            tool_call_id: "call".into(),
            source: "bash".into(),
            id: id.into(),
            version: "v1".into(),
            details: "exact call".into(),
        },
        title: "Run fixture".into(),
        reason: "Exact requested command".into(),
        persistent: false,
        blocking: true,
        expires_at: None,
    }
}

/// A reviewer that is registered only so new requests queue for review; the
/// tests never run a review pass, so it is never called.
struct UnusedReviewer;

#[async_trait::async_trait]
impl ReviewProvider for UnusedReviewer {
    async fn assess(
        &self,
        _request: &otto_core::approval::Request,
        _context: &ReviewContext,
        _cancel: &CancellationToken,
    ) -> Result<ReviewAssessment, String> {
        Err("the test never runs a review".into())
    }
}

/// A runner whose approval binding is `service`, with tasks `t1` and `t2`
/// registered and running.
fn approval_runner(service: &Arc<otto_approval::Service>) -> (Arc<Runner>, Arc<Tasks>) {
    let provider = FakeProvider::new();
    let tasks = Arc::new(Tasks::new());
    let mut config = test_config(&provider, &tasks, Vec::new());
    config.approval = Some((Arc::clone(service), approval_scope("")));
    let (runner, _) = runner(config);
    for _ in 0..2 {
        let task = tasks.add(Task::default(), None, None).expect("add task");
        tasks.mark_running(&task.id, base());
    }
    (runner, tasks)
}

fn task(tasks: &Tasks, id: &str) -> Task {
    tasks.get(id).expect("task exists")
}

#[test]
fn parent_text_adds_the_missing_report_notice_only_past_the_cap() {
    let provider = FakeProvider::new();
    let tasks = Arc::new(Tasks::new());
    let mut config = test_config(&provider, &tasks, Vec::new());
    config.max_output_bytes = 10;
    let (runner, _) = runner(config);
    let task = Task {
        id: "t1".into(),
        status: TaskStatus::Succeeded,
        ..Task::default()
    };

    // Exactly at the cap: nothing was cut, so no report pointer is needed.
    assert_eq!(runner.parent_text(&task, "0123456789"), "0123456789");
    // One byte past the cap: the preview is truncated and, with no report
    // directory bound, the notice says no artifact was saved.
    assert_eq!(
        runner.parent_text(&task, "0123456789A"),
        "0123456789\n[truncated: 1 bytes omitted]\n[Full report file unavailable; no artifact was saved. \
         The result remains in task/session history.]"
    );
}

#[test]
fn a_zero_max_parallel_means_four_concurrent_children() {
    let provider = FakeProvider::new();
    let tasks = Arc::new(Tasks::new());
    let mut config = test_config(&provider, &tasks, Vec::new());
    config.max_parallel = 0;
    let (defaulted, _) = runner(config);
    assert_eq!(defaulted.max_parallel(), 4);

    let tasks = Arc::new(Tasks::new());
    let mut config = test_config(&provider, &tasks, Vec::new());
    config.max_parallel = 7;
    let (configured, _) = runner(config);
    assert_eq!(configured.max_parallel(), 7);
}

#[test]
fn sessions_returns_the_configured_repository() {
    let provider = FakeProvider::new();
    let tasks = Arc::new(Tasks::new());
    let (without, _) = runner(test_config(&provider, &tasks, Vec::new()));
    assert!(without.sessions().is_none());

    let repository: Arc<dyn otto_session::SessionRepository> =
        Arc::new(otto_session::PosixSessionRepository::new(
            Arc::new(otto_fs::PosixDriver),
            otto_session::lease::new_keeper(),
        ));
    let tasks = Arc::new(Tasks::new());
    let mut config = test_config(&provider, &tasks, Vec::new());
    config.sessions = Some(Arc::clone(&repository));
    let (with, _) = runner(config);
    let returned = with.sessions().expect("the repository is configured");
    assert!(std::ptr::addr_eq(
        returned as *const dyn otto_session::SessionRepository,
        Arc::as_ptr(&repository)
    ));
}

#[test]
fn activity_reports_a_pending_approval_only_for_the_running_task_that_owns_it() {
    let service = Arc::new(otto_approval::Service::in_memory().expect("approval service"));
    let (runner, tasks) = approval_runner(&service);
    service.create(proposal("t1", "first")).expect("create");
    let activity = service
        .activity_snapshot(WORKSPACE, Some(PARENT_SESSION))
        .expect("activity");
    assert_eq!(activity.requests.len(), 1, "the request waits for a person");

    assert_eq!(runner.activity(&task(&tasks, "t1")), "waiting_for_approval");
    assert_eq!(runner.activity(&task(&tasks, "t2")), "provider_or_runtime");

    // A task that is not running reports its registry phase even when an
    // approval request names it.
    let queued = Task {
        status: TaskStatus::Queued,
        ..task(&tasks, "t1")
    };
    assert_eq!(runner.activity(&queued), "provider_or_runtime");
}

#[test]
fn activity_reports_an_approval_under_review_only_for_the_task_that_owns_it() {
    let service = Arc::new(otto_approval::Service::in_memory().expect("approval service"));
    let (runner, tasks) = approval_runner(&service);
    service
        .register_reviewer(WORKSPACE, PARENT_SESSION, Arc::new(UnusedReviewer))
        .expect("register reviewer");
    let mut context = ReviewContext {
        trusted_user_messages: vec!["Run it.".into()],
        instructions: vec!["Keep targets bounded.".into()],
        policy_digest: "instructions-v1".into(),
        ..ReviewContext::default()
    };
    context.refresh_digest();
    service
        .set_review_context(WORKSPACE, PARENT_SESSION, context)
        .expect("review context");
    service.create(proposal("t1", "first")).expect("create");
    let activity = service
        .activity_snapshot(WORKSPACE, Some(PARENT_SESSION))
        .expect("activity");
    assert_eq!(activity.requests.len(), 0, "{activity:?}");
    assert_eq!(activity.reviewing.len(), 1, "{activity:?}");

    assert_eq!(runner.activity(&task(&tasks, "t1")), "approval_review");
    assert_eq!(runner.activity(&task(&tasks, "t2")), "provider_or_runtime");
}

#[test]
fn activity_without_an_approval_binding_is_the_registry_phase() {
    let provider = FakeProvider::new();
    let tasks = Arc::new(Tasks::new());
    let (runner, _) = runner(test_config(&provider, &tasks, Vec::new()));
    let added = tasks.add(Task::default(), None, None).expect("add task");
    assert_eq!(runner.activity(&task(&tasks, &added.id)), "queued");
    tasks.mark_running(&added.id, base());
    assert_eq!(
        runner.activity(&task(&tasks, &added.id)),
        "provider_or_runtime"
    );
    let unknown = Task {
        id: "t9".into(),
        ..Task::default()
    };
    assert_eq!(runner.activity(&unknown), "unknown");
}

#[tokio::test]
async fn a_start_that_fails_after_registration_cancels_the_registered_task() {
    let provider = FakeProvider::new();
    let tasks = Arc::new(Tasks::new());
    let mut config = test_config(&provider, &tasks, Vec::new());
    config.template.now = Arc::new(base);
    config.catalog = catalog(vec![Definition {
        write_policy: WritePolicy::OwnedPaths,
        write_paths: Vec::new(),
        ..definition("owner")
    }]);
    let (runner, _) = runner(config);

    let error = runner
        .start(StartRequest {
            agent: "owner".into(),
            prompt: "edit docs".into(),
            ..StartRequest::default()
        })
        .await
        .expect_err("an owned_paths definition without write_paths cannot start");
    assert_eq!(
        error,
        StartError::WritePolicy("write_policy owned_paths has no write_paths".into())
    );

    let task = task(&tasks, "t1");
    assert_eq!(task.status, TaskStatus::Canceled);
    assert_eq!(task.finished_at, Some(base()));
    assert!(provider.requests().is_empty(), "the child never ran");
    let notices = tasks.notifications().snapshot();
    assert_eq!(notices.len(), 1, "{notices:?}");
    assert_eq!(notices[0].kind, Some(NotificationKind::TaskFinished));
    assert_eq!(
        notices[0].text,
        "[task-notification] task t1 (owner) canceled · 0s · 0 tool calls"
    );
}

/// Writes an interrupted child transcript for `task_id` named `name`, with
/// the prompt as its first user message and a dangling tool call.
fn named_interrupted_fixture(parent: &std::path::Path, task_id: &str, name: &str) {
    let file = format!("{task_id}-child");
    let store = otto_session::Store::create_child_lazy(
        parent,
        &file,
        crate::doubles::header("child", parent.parent().expect("dir")),
    )
    .expect("child store");
    let spec = serde_json::to_string(&TaskSpecData {
        agent: String::new(),
        id: task_id.into(),
        name: name.into(),
        description: String::new(),
        model: "test-model".into(),
        model_source: crate::tasks::ModelSource::Unknown,
        context: "fresh".into(),
        prompt: "look at this".into(),
        definition: None,
        parent_tool_call_id: String::new(),
    })
    .expect("serialize task_spec");
    store
        .append_custom_entry(TASK_SPEC_CUSTOM_TYPE, &spec)
        .expect("append task_spec");
    store
        .append_message(&Message {
            created_at: Utc::now(),
            ..user_message("u1", "look at this")
        })
        .expect("append prompt");
    store
        .append_message(&dangling_call())
        .expect("append dangling call");
    let result = serde_json::to_string(&TaskResultData {
        status: interrupted::INTERRUPTED_STATUS,
        error: "",
    })
    .expect("serialize task_result");
    store
        .append_custom_entry(TASK_RESULT_CUSTOM_TYPE, &result)
        .expect("append task_result");
    store.close().expect("close");
}

#[tokio::test]
async fn resume_finds_an_interrupted_task_by_its_name() {
    let dir = tempfile::tempdir().expect("dir");
    let parent_path = dir.path().join("parent.jsonl");
    named_interrupted_fixture(&parent_path, "t1", "lint-check");

    let provider = FakeProvider::new();
    provider.add_route(match_any, vec![assistant_text("done", Usage::default())]);
    let tasks = Arc::new(Tasks::new());
    let config = config_with_children_dir(&provider, &tasks, parent_path.with_extension(""));
    let (runner, _) = runner(config);

    let task = runner
        .resume("lint-check", "continue please".to_string())
        .await
        .expect("resume by name succeeds");
    assert_eq!(task.id, "t1");
    assert_eq!(task.name, "lint-check");
    assert_eq!(wait_final(&tasks, "t1").await.status, TaskStatus::Succeeded);
}

fn shared(provider: &Arc<FakeProvider>) -> SharedProvider {
    SharedProvider {
        provider: Arc::clone(provider) as Arc<dyn Provider + Send + Sync>,
        timeout: None,
        cancellation_grace: Duration::from_millis(50),
    }
}

async fn complete(provider: &SharedProvider, control: &Control) -> ProviderSettlement {
    let mut sink = |_event: otto_core::provider::StreamEvent| {};
    provider
        .complete(&Request::default(), &mut sink, control)
        .await
}

#[tokio::test]
async fn an_operation_stopped_before_admission_maps_its_reason_to_the_provider_error() {
    let fake = FakeProvider::new();
    let provider = shared(&fake);

    let expired = Control::new(Deadline::after(Duration::ZERO));
    let settlement = complete(&provider, &expired).await;
    assert!(
        matches!(settlement.result, Err(ProviderError::DeadlineExceeded)),
        "{settlement:?}"
    );
    assert_eq!(settlement.attempts, 0);
    assert_eq!(
        settlement.outcome.disposition,
        OperationDisposition::DeadlineExceeded
    );
    assert_eq!(
        settlement.outcome.effect_certainty,
        EffectCertainty::NotStarted
    );

    for reason in [
        OperationStopReason::UserCancellation,
        OperationStopReason::Shutdown,
    ] {
        let stopped = Control::new(Deadline::unlimited());
        stopped.stop(reason);
        let settlement = complete(&provider, &stopped).await;
        assert!(
            matches!(settlement.result, Err(ProviderError::Cancelled)),
            "{reason:?}: {settlement:?}"
        );
        assert_eq!(settlement.outcome.stop_reason, Some(reason));
    }
    assert!(fake.requests().is_empty(), "no request was admitted");
}

/// Starts a call on a provider that never settles, stops `control` with
/// `reason` once the call is in flight, and returns the settlement produced
/// after the cancellation grace.
async fn stop_in_flight(reason: OperationStopReason) -> ProviderSettlement {
    let fake = FakeProvider::new();
    let entered = Arc::new(tokio::sync::Notify::new());
    let signal = Arc::clone(&entered);
    fake.set_hook(Arc::new(move |_cancel, _request| {
        let signal = Arc::clone(&signal);
        Box::pin(async move {
            signal.notify_one();
            std::future::pending::<()>().await;
        })
    }));
    let provider = shared(&fake);
    let control = Control::new(Deadline::unlimited());
    let call = complete(&provider, &control);
    tokio::pin!(call);
    tokio::select! {
        _ = &mut call => panic!("the call settled before it was stopped"),
        () = entered.notified() => {}
    }
    control.stop(reason);
    call.await
}

#[tokio::test(start_paused = true)]
async fn an_in_flight_call_that_ignores_a_deadline_stop_settles_as_deadline_exceeded() {
    let settlement = stop_in_flight(OperationStopReason::Deadline).await;
    assert!(
        matches!(settlement.result, Err(ProviderError::DeadlineExceeded)),
        "{settlement:?}"
    );
    assert_eq!(settlement.attempts, 1);
    assert_eq!(
        settlement.outcome.effect_certainty,
        EffectCertainty::Unknown
    );
    assert_eq!(
        settlement.outcome.stop_reason,
        Some(OperationStopReason::Deadline)
    );
}

#[tokio::test(start_paused = true)]
async fn an_in_flight_call_that_ignores_a_cancellation_settles_as_cancelled() {
    let settlement = stop_in_flight(OperationStopReason::UserCancellation).await;
    assert!(
        matches!(settlement.result, Err(ProviderError::Cancelled)),
        "{settlement:?}"
    );
    assert_eq!(settlement.attempts, 1);
    assert_eq!(
        settlement.outcome.effect_certainty,
        EffectCertainty::Unknown
    );
    assert_eq!(
        settlement.outcome.stop_reason,
        Some(OperationStopReason::UserCancellation)
    );
}
