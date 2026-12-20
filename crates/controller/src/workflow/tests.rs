use super::*;

#[test]
fn tool_outcomes_distinguish_success_retryable_failure_and_unknown_effect() {
    use EffectCertainty::*;
    use OperationDisposition::*;
    assert_eq!(
        tool_outcome("ok", false, Succeeded, Completed),
        Outcome::Succeeded {
            result: "ok".into()
        }
    );
    assert_eq!(
        tool_outcome("bad input", true, Error, NotStarted),
        Outcome::Failed {
            message: "bad input".into()
        }
    );
    assert_eq!(
        tool_outcome("HTTP 503 from upstream", true, Error, KnownNoEffect),
        Outcome::Errored {
            message: "HTTP 503 from upstream".into(),
            transient: true
        }
    );
    assert_eq!(
        tool_outcome("slow", true, DeadlineExceeded, NotStarted),
        Outcome::Errored {
            message: "slow".into(),
            transient: true
        }
    );
    assert!(matches!(
        tool_outcome("lost", true, Interrupted, Unknown),
        Outcome::Interrupted { .. }
    ));
}

fn run_named(phase: otto_workflow::engine::RunPhase, message: &str) -> Run {
    let bundle = otto_workflow::validate::Bundle {
        document: otto_workflow::spec::parse(
            "apiVersion: otto.dev/v1alpha1\nkind: Workflow\nmetadata: { name: ship }\nspec:\n  entrypoint: gate\n  templates:\n  - name: gate\n    suspend: {}\n",
        )
        .unwrap(),
        refs: Default::default(),
    };
    let mut state = otto_workflow::engine::init("r1", &bundle, &Default::default(), 0).unwrap();
    state.phase = phase;
    state.message = message.into();
    Run {
        id: "r1".into(),
        workspace: "/ws".into(),
        name: "ship".into(),
        revision: 1,
        bundle,
        state,
        idempotency_key: String::new(),
        created_at_ms: 0,
        updated_at_ms: 0,
    }
}

#[test]
fn notices_name_the_run_the_step_and_how_to_answer() {
    let run = run_named(otto_workflow::engine::RunPhase::Waiting, "");
    let gate = gate_notice(&run, "main.approve", "Ship it?");
    assert!(gate.contains("ship (r1)"), "{gate}");
    assert!(
        gate.contains("otto workflow decide r1 main.approve approve"),
        "{gate}"
    );
    let done = finished_notice(&run_named(
        otto_workflow::engine::RunPhase::Failed,
        "step x failed",
    ));
    assert_eq!(done, "[workflow] ship (r1) ended: failed - step x failed");
}

#[tokio::test]
async fn a_gate_reaches_the_session_as_a_notice_with_the_bell() {
    use otto_workflow::driver::Notifier;
    let workspace = tempfile::tempdir().unwrap();
    let sessions = tempfile::tempdir().unwrap();
    let controller = Arc::new(crate::fixtures::controller(workspace.path(), sessions.path()).await);
    let notifier = ControllerNotifier(Arc::downgrade(&controller));
    let run = run_named(otto_workflow::engine::RunPhase::Waiting, "");
    notifier.gate(&run, "main", "Ship it?");
    assert!(controller.take_bell());
    // A client that follows notices by id (serve, ACP) sees the same line.
    let (routed, _) = controller.routed_notices_since(0);
    assert!(routed.iter().any(|n| n.text.contains("waits at step main")));
    let notices = controller.take_notices();
    assert!(
        notices.iter().any(|n| n.contains("waits at step main")),
        "{notices:?}"
    );
    drop(controller);
    notifier.finished(&run); // no controller left: a no-op, never a panic
}

#[test]
fn a_tool_result_is_a_success_only_without_an_error_and_with_a_succeeded_disposition() {
    use EffectCertainty::*;
    use OperationDisposition::*;
    assert_eq!(
        tool_outcome("refused", false, Error, NotStarted),
        Outcome::Failed {
            message: "refused".into()
        }
    );
    assert_eq!(
        tool_outcome("partial", true, Succeeded, Completed),
        Outcome::Failed {
            message: "partial".into()
        }
    );
}

#[test]
fn an_interrupted_or_cancelled_tool_is_errored_and_transient_only_with_a_marker() {
    use EffectCertainty::*;
    use OperationDisposition::*;
    for disposition in [Interrupted, Cancelled] {
        assert_eq!(
            tool_outcome("stopped by the user", true, disposition, KnownNoEffect),
            Outcome::Errored {
                message: "stopped by the user".into(),
                transient: false
            },
            "{disposition:?}"
        );
        assert_eq!(
            tool_outcome("connection reset", true, disposition, KnownNoEffect),
            Outcome::Errored {
                message: "connection reset".into(),
                transient: true
            },
            "{disposition:?}"
        );
    }
}

#[tokio::test]
async fn the_finished_notice_reaches_the_session() {
    use otto_workflow::driver::Notifier;
    let workspace = tempfile::tempdir().unwrap();
    let sessions = tempfile::tempdir().unwrap();
    let controller = Arc::new(crate::fixtures::controller(workspace.path(), sessions.path()).await);
    let notifier = ControllerNotifier(Arc::downgrade(&controller));
    notifier.finished(&run_named(otto_workflow::engine::RunPhase::Succeeded, ""));
    assert!(controller.take_bell());
    assert_eq!(
        controller.take_notices(),
        ["[workflow] ship (r1) ended: succeeded"]
    );
}

#[tokio::test]
async fn the_worker_starts_only_with_a_workflow_store() {
    let workspace = tempfile::tempdir().unwrap();
    let sessions = tempfile::tempdir().unwrap();
    let without = Arc::new(crate::fixtures::controller(workspace.path(), sessions.path()).await);
    assert!(spawn_worker(without, CancellationToken::new()).is_none());

    let workspace = tempfile::tempdir().unwrap();
    let sessions = tempfile::tempdir().unwrap();
    let mut builder = otto_assembly::fixtures::builder(workspace.path(), sessions.path());
    builder.shared_mut().workflow = Some(Arc::new(
        otto_workflow::sqlite::SqliteStore::open_in_memory().unwrap(),
    ));
    let runtime = otto_assembly::fixtures::initial_runtime(&builder);
    let session = builder.create_session(&runtime).unwrap();
    let runner = builder.build_runner(&session, &runtime).await.unwrap();
    let info = builder.runtime_info(&runtime);
    let controller = Arc::new(crate::Controller::new(builder, true, session, runner, info));
    let shutdown = CancellationToken::new();
    let worker = spawn_worker(controller, shutdown.clone()).expect("a worker with a store");
    shutdown.cancel();
    tokio::time::timeout(Duration::from_secs(30), worker)
        .await
        .expect("the worker ends on shutdown")
        .unwrap();
}

/// A runner whose sub-agent catalog has the read-only agent `reader` and the
/// writing agent `writer`, and whose child provider answers `step done`.
async fn agent_runner(root: &std::path::Path) -> (Arc<Runner>, Arc<otto_subagent::tasks::Tasks>) {
    use otto_core::model::Usage;
    use otto_subagent::doubles::{FakeProvider, assistant_text, match_any};
    let agents = root.join("agents");
    for (name, extra) in [("reader", "write_policy: read_only\n"), ("writer", "")] {
        std::fs::create_dir_all(agents.join(name)).unwrap();
        std::fs::write(
            agents.join(name).join("AGENT.md"),
            format!("---\nname: {name}\ndescription: the {name} agent\n{extra}---\nDo the step.\n"),
        )
        .unwrap();
    }
    let (catalog, warnings) = otto_subagent::Catalog::discover(&[agents]);
    assert!(warnings.is_empty(), "{warnings:?}");
    let sessions = root.join("sessions");
    std::fs::create_dir_all(&sessions).unwrap();
    let builder = otto_assembly::fixtures::builder(root, &sessions);
    let runtime = otto_assembly::fixtures::initial_runtime(&builder);
    let session = builder.create_session(&runtime).unwrap();
    let tasks = Arc::new(otto_subagent::tasks::Tasks::new());
    let child_provider = FakeProvider::new();
    child_provider.add_route(
        match_any,
        vec![assistant_text("step done", Usage::default())],
    );
    let mut config = otto_subagent::doubles::test_config(&child_provider, &tasks, Vec::new());
    config.catalog = catalog;
    let (subagents, _) = otto_subagent::runner::Runner::new(config).expect("valid config");
    let mut runner = Runner::scripted(
        session,
        FakeProvider::new() as Arc<dyn otto_core::provider::Provider + Send + Sync>,
        Arc::clone(&tasks),
    );
    runner.install_subagents(Arc::new(subagents));
    (Arc::new(runner), tasks)
}

fn agent_work(agent: &str) -> Work {
    Work::Agent {
        agent: agent.into(),
        model: String::new(),
        prompt: "check".into(),
    }
}

#[tokio::test]
async fn only_a_named_read_only_or_propose_only_agent_is_read_only() {
    let root = tempfile::tempdir().unwrap();
    let (runner, _tasks) = agent_runner(root.path()).await;
    let executor = ControllerExecutor::new(Arc::new(move || Some(Arc::clone(&runner))));
    assert_eq!(
        executor.safety(&agent_work("reader")),
        RetrySafety::ReadOnly
    );
    assert_eq!(
        executor.safety(&agent_work("writer")),
        RetrySafety::NonIdempotent
    );
    assert_eq!(executor.safety(&agent_work("")), RetrySafety::NonIdempotent);
    assert_eq!(
        executor.safety(&agent_work("unknown")),
        RetrySafety::NonIdempotent
    );
}

#[tokio::test]
async fn an_agent_step_starts_a_task_with_the_step_identity_and_model() {
    let root = tempfile::tempdir().unwrap();
    let (runner, tasks) = agent_runner(root.path()).await;
    let executor = ControllerExecutor::new(Arc::new(move || Some(Arc::clone(&runner))));
    let run = run_named(otto_workflow::engine::RunPhase::Running, "");
    let attempt = Attempt {
        node: "main".into(),
        attempt: 2,
        idempotency_key: "key-7".into(),
        work: Work::Agent {
            agent: "reader".into(),
            model: "gpt-child".into(),
            prompt: "Summarize the diff.".into(),
        },
        timeout_ms: None,
    };
    let outcome = tokio::time::timeout(
        Duration::from_secs(30),
        executor.execute(&run, &attempt, &CancellationToken::new()),
    )
    .await
    .expect("the step ends");
    assert_eq!(
        outcome,
        Outcome::Succeeded {
            result: "step done".into()
        }
    );
    let task = tasks.list().remove(0);
    assert_eq!(
        task.prompt,
        "Summarize the diff.\n\n[workflow ship step main attempt 2; idempotency key key-7]"
    );
    assert_eq!(task.description, "workflow ship step main");
    assert_eq!(task.agent, "reader");
    assert_eq!(task.model, "gpt-child");
}
