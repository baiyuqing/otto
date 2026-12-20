//! Runner accessors and test seams: the boundary flag, task control, skill
//! catalogs, sub-agents, the session mailbox and timers, workflow tool calls,
//! the scheduled authorization label and `close`.

use super::*;
use otto_approval::reviewer::{ReviewContext, ReviewProvider};
use otto_core::approval::{Authority, Kind as ApprovalKind, ReviewStatus, Scope, Subject};
use otto_core::inbox::Notification;
use otto_core::model::{OperationDisposition, OperationOutcome};
use otto_core::tool::ToolResult;
use otto_subagent::doubles::{StubTool, raw, test_config};

/// A reviewer that is registered but never asked: the tests read only the
/// review status a new request gets.
struct UnusedReviewer;

#[async_trait::async_trait]
impl ReviewProvider for UnusedReviewer {
    async fn assess(
        &self,
        _request: &otto_core::approval::Request,
        _context: &ReviewContext,
        _cancel: &CancellationToken,
    ) -> std::result::Result<otto_core::approval::ReviewAssessment, String> {
        Err("the service is not started, so no review runs".into())
    }
}

fn review_scope() -> Scope {
    Scope {
        workspace: "/review-fixture".into(),
        session_id: "root".into(),
        task_id: String::new(),
        run_id: String::new(),
    }
}

fn proposal(call: &str) -> otto_approval::Proposal {
    otto_approval::Proposal {
        kind: ApprovalKind::Authorization,
        authority: Authority::Boundary,
        scope: review_scope(),
        subject: Subject {
            source: "sandbox".into(),
            id: format!("exact-{call}"),
            version: "1".into(),
            tool_call_id: call.into(),
            details: r#"{"command":"printf reviewed"}"#.into(),
        },
        title: "Run fixture".into(),
        reason: "Requested fixture operation".into(),
        persistent: false,
        blocking: true,
        expires_at: None,
    }
}

#[test]
fn a_runner_with_an_incomplete_redactor_refuses_dynamic_content() {
    let provider = answering("unused");
    let mut runner = scripted(&provider);
    assert!(runner.allows_dynamic_content());

    runner.agent = Agent::with_redactor(
        ProviderClient::Scripted(Arc::clone(&provider) as Arc<dyn Provider + Send + Sync>),
        Registry::new(Vec::new()).expect("empty registry"),
        runner.session().clone(),
        Options::default(),
        Redactor::with_completeness(&[], false),
    );
    assert!(!runner.allows_dynamic_content());
}

#[test]
fn task_control_returns_the_runner_s_own_control() {
    let runner = scripted(&answering("unused"));
    assert!(Arc::ptr_eq(&runner.task_control(), &runner.task_control));
    assert!(Arc::ptr_eq(
        &runner.task_control().steering(),
        &runner.steering()
    ));
}

#[test]
fn installed_skill_catalogs_are_the_ones_the_runner_reports() {
    let installed = tempfile::tempdir().expect("installed skills");
    let discovered = tempfile::tempdir().expect("discovered skills");
    crate::fixtures::write_skill(installed.path(), "alpha", "Alpha skill", "Do alpha.");
    crate::fixtures::write_skill(discovered.path(), "beta", "Beta skill", "Do beta.");
    let (skills, warnings) = Catalog::discover(&[installed.path().join(".otto/skills")]);
    assert!(warnings.is_empty(), "{warnings:?}");
    let (discovered_skills, warnings) =
        Catalog::discover(&[discovered.path().join(".otto/skills")]);
    assert!(warnings.is_empty(), "{warnings:?}");

    let mut runner = scripted(&answering("unused"));
    assert!(runner.skills().is_empty());
    runner.install_skill_catalogs(skills, discovered_skills);

    let names = |catalog: &Catalog| -> Vec<String> {
        catalog
            .skills()
            .iter()
            .map(|skill| skill.name.clone())
            .collect()
    };
    assert_eq!(names(runner.skills()), vec!["alpha"]);
    assert_eq!(names(&runner.discovered_skills), vec!["beta"]);
}

#[test]
fn installed_sub_agents_are_the_ones_the_runner_reports() {
    let provider = answering("unused");
    let tasks = Arc::new(Tasks::new());
    let (subagents, warnings) =
        otto_subagent::runner::Runner::new(test_config(&provider, &tasks, Vec::new()))
            .expect("sub-agent runner");
    assert!(warnings.is_empty(), "{warnings:?}");
    let subagents = Arc::new(subagents);

    let mut runner = scripted(&provider);
    assert!(runner.subagents().is_none());
    runner.install_subagents(Arc::clone(&subagents));
    let reported = runner.subagents().expect("installed sub-agents");
    assert!(Arc::ptr_eq(&reported, &subagents));
}

#[test]
fn the_session_mailbox_and_timers_are_the_scripted_session_s_own() {
    let tasks = Arc::new(Tasks::new());
    let runner = Runner::scripted(
        SharedSession::memory(Header::default()),
        answering("unused") as Arc<dyn Provider + Send + Sync>,
        Arc::clone(&tasks),
    );
    tasks.notifications().push(Notification {
        task_id: "t1".into(),
        text: "child finished".into(),
        ..Notification::default()
    });
    assert_eq!(runner.mailbox().len(), 1);

    let resources = runner.session().resources().expect("scripted resources");
    let reminders = runner.reminders().expect("sub-agents are on");
    assert!(Arc::ptr_eq(
        reminders,
        resources.reminders().expect("session timers")
    ));
}

#[tokio::test]
async fn a_workflow_tool_call_without_a_timeout_runs_the_registered_tool() {
    let tool = StubTool::new(
        "probe",
        ToolResult {
            content: "probed".into(),
            ..ToolResult::default()
        },
    );
    let calls = tool.counter();
    let runner = Runner::scripted_with_tools(
        SharedSession::memory(Header::default()),
        answering("unused") as Arc<dyn Provider + Send + Sync>,
        Arc::new(Tasks::new()),
        vec![tool.boxed()],
    );
    let arguments = raw("{}");
    let (execution, safety) = runner
        .execute_tool(
            "step-1",
            "probe",
            &arguments,
            None,
            &CancellationToken::new(),
        )
        .await
        .expect("the call is admitted");

    assert_eq!(execution.result.content, "probed");
    assert!(!execution.result.is_error);
    assert_eq!(
        execution.outcome.disposition,
        OperationDisposition::Succeeded
    );
    assert_eq!(safety, runner.tool_retry_safety("probe"));
    assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 1);
}

#[tokio::test]
async fn a_workflow_tool_call_with_a_zero_timeout_is_refused_before_it_starts() {
    let tool = StubTool::new("probe", ToolResult::default());
    let calls = tool.counter();
    let runner = Runner::scripted_with_tools(
        SharedSession::memory(Header::default()),
        answering("unused") as Arc<dyn Provider + Send + Sync>,
        Arc::new(Tasks::new()),
        vec![tool.boxed()],
    );
    let arguments = raw("{}");
    let (execution, _) = runner
        .execute_tool(
            "step-1",
            "probe",
            &arguments,
            Some(Duration::ZERO),
            &CancellationToken::new(),
        )
        .await
        .expect("the call returns a refusal");

    assert_eq!(execution.result.content, "operation deadline exceeded");
    assert!(execution.result.is_error);
    assert_eq!(
        execution.outcome,
        OperationOutcome {
            disposition: OperationDisposition::DeadlineExceeded,
            effect_certainty: otto_core::model::EffectCertainty::NotStarted,
            stop_reason: Some(OperationStopReason::Deadline),
        }
    );
    assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 0);
}

#[test]
fn a_scheduled_authorization_label_is_set_once_and_never_replaced() {
    let runner = scripted(&answering("unused"));
    runner.set_scheduled_authorization_run("first");
    assert_eq!(*runner.authorization_run.lock().unwrap(), "schedule:first");
    runner.set_scheduled_authorization_run("second");
    assert_eq!(*runner.authorization_run.lock().unwrap(), "schedule:first");
}

/// `close` unregisters the runner's reviewer: a request created afterwards
/// needs a human, while one created before was queued for the reviewer.
#[test]
fn close_unregisters_the_runner_s_reviewer() {
    let service = Arc::new(otto_approval::Service::in_memory().expect("approval store"));
    let scope = review_scope();
    let reviewer: Arc<dyn ReviewProvider> = Arc::new(UnusedReviewer);
    service
        .register_reviewer(&scope.workspace, &scope.session_id, Arc::clone(&reviewer))
        .expect("register");
    let mut context = ReviewContext {
        trusted_user_messages: vec!["Run the fixture.".into()],
        policy_digest: "fixed-instructions-v1".into(),
        ..ReviewContext::default()
    };
    context.refresh_digest();
    service
        .set_review_context(&scope.workspace, &scope.session_id, context)
        .expect("context");
    let mut runner = scripted(&answering("unused"));
    runner.approvals = Some((Arc::clone(&service), scope));
    runner.review_provider = Some(reviewer);

    let before = service.create(proposal("call-1")).expect("create");
    assert_eq!(
        before.review.expect("review metadata").status,
        ReviewStatus::Queued
    );
    runner.close();
    let after = service.create(proposal("call-2")).expect("create");
    assert_eq!(
        after.review.expect("review metadata").status,
        ReviewStatus::HumanRequired
    );
}
