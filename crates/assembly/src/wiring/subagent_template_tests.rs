//! The parent settings each sub-agent inherits through the `OptionsTemplate`
//! that `Builder::build_subagents` fills in, observed in the child's provider
//! requests, its diagnostics records, its step and progress stops, and the
//! virtual times at which its deadlines fire.

use super::*;
use otto_core::model::Usage;
use otto_subagent::doubles::{FakeProvider, Hook, StubTool, assistant_text, assistant_tool_call};
use otto_subagent::runner::StartRequest;
use otto_subagent::{Task, TaskStatus};
use std::sync::Mutex;
use std::time::Duration;

/// A builder over a temporary home, a scripted provider and a lazy session
/// with sub-agent resources. `scripted_subagents` adds the home to
/// `TEST_SCRIPTED_SUBAGENT_HOMES`, which a scripted client needs before
/// `build_subagents` composes a runner for it.
pub(super) struct Harness {
    pub(super) root: tempfile::TempDir,
    pub(super) builder: Builder,
    pub(super) runtime: Runtime,
    pub(super) provider: Arc<FakeProvider>,
    pub(super) session: SharedSession,
    _guard: crate::fixtures::ProviderGuard,
}

/// What [`Harness::build`] returns: the runner (if any), the parent tools
/// `build_subagents` appended and the session resources.
pub(super) type Built = (
    Option<Arc<SubagentRunner>>,
    Vec<Box<dyn Tool + Send + Sync>>,
    Arc<crate::session_resources::SessionResources>,
);

impl Harness {
    pub(super) fn new(scripted_subagents: bool) -> Self {
        Self::with_runtime(scripted_subagents, |_| {})
    }

    pub(super) fn with_runtime(
        scripted_subagents: bool,
        configure: impl FnOnce(&mut Runtime),
    ) -> Self {
        let root = tempfile::tempdir().expect("root");
        let builder = crate::fixtures::builder(root.path(), &root.path().join("sessions"));
        let mut runtime = Runtime {
            provider_type: "openai-compatible".to_string(),
            model: "parent-model".to_string(),
            thinking: "high".to_string(),
            max_output_bytes: 4096,
            ..Runtime::default()
        };
        configure(&mut runtime);
        let provider = FakeProvider::new();
        let guard = crate::fixtures::register_provider(builder.home.clone(), provider.clone());
        if scripted_subagents {
            crate::builder::TEST_SCRIPTED_SUBAGENT_HOMES
                .lock()
                .unwrap()
                .push(builder.home.clone());
        }
        let session = builder.create_session(&runtime).expect("session");
        Self {
            root,
            builder,
            runtime,
            provider,
            session,
            _guard: guard,
        }
    }

    /// Calls `build_subagents` with `child_tools` and no plugin hooks;
    /// returns the runner (if any), the parent tools it appended and the
    /// session resources.
    pub(super) fn build(&self, child_tools: Vec<Box<dyn Tool + Send + Sync>>) -> Built {
        self.build_with(child_tools, None, None)
    }

    /// [`Harness::build`] with the plugin hook runtime and session guard
    /// that `build_subagents` passes to each child.
    pub(super) fn build_with(
        &self,
        child_tools: Vec<Box<dyn Tool + Send + Sync>>,
        extensions: Option<Arc<otto_plugin::hooks::Runtime>>,
        hook_guard: Option<Arc<otto_plugin::hooks::SessionGuard>>,
    ) -> Built {
        let client = ProviderClient::Scripted(self.provider.clone());
        let mut tools = Vec::new();
        let mut stderr = Vec::new();
        let redactor = Redactor::with_completeness(&[], true);
        let prompt_for = self.builder.child_prompt_for(&self.runtime, "host", "");
        let resources = self
            .builder
            .session_resources(&self.session, true, 4096, &mut stderr);
        let runner = self
            .builder
            .build_subagents(
                &mut tools,
                &catalogs(),
                &client,
                &[],
                &redactor,
                &self.runtime,
                &self.session,
                prompt_for,
                child_tools,
                extensions,
                hook_guard,
                &mut stderr,
            )
            .expect("build_subagents");
        (runner, tools, resources)
    }
}

pub(super) fn catalogs() -> CatalogWiring {
    CatalogWiring {
        discovered_skills: otto_skill::Catalog::default(),
        skills: otto_skill::Catalog::default(),
        skill_section: String::new(),
        agents: otto_config::AgentsRuntime {
            enabled: true,
            roots: Vec::new(),
            max_parallel: 4,
        },
        agent_catalog: otto_subagent::Catalog::default(),
        agent_section: String::new(),
    }
}

pub(super) async fn wait(runner: &SubagentRunner, task: &Task, limit: Duration) -> Task {
    tokio::time::timeout(
        limit,
        runner.tasks().wait(&task.id, &CancellationToken::new()),
    )
    .await
    .expect("the child finishes within the limit")
    .expect("the task exists")
}

async fn run_child(runner: &Arc<SubagentRunner>, limit: Duration) -> Task {
    let task = runner
        .start(StartRequest {
            prompt: "work".into(),
            ..StartRequest::default()
        })
        .await
        .expect("start");
    wait(runner, &task, limit).await
}

fn diagnostics_records(home: &Path) -> Vec<serde_json::Value> {
    std::fs::read_dir(home.join(".otto/logs"))
        .expect("diagnostics directory")
        .filter_map(Result::ok)
        .filter(|entry| entry.file_name().to_string_lossy().ends_with(".jsonl"))
        .flat_map(|entry| {
            std::fs::read_to_string(entry.path())
                .expect("diagnostics file")
                .lines()
                .map(|line| serde_json::from_str(line).expect("json record"))
                .collect::<Vec<serde_json::Value>>()
        })
        .collect()
}

#[tokio::test]
async fn a_child_inherits_the_model_thinking_provider_operation_ids_and_diagnostics() {
    let harness = Harness::new(true);
    harness
        .builder
        .logger
        .enable_diagnostics(harness.root.path(), "test")
        .expect("diagnostics");
    harness.provider.add_route(
        otto_subagent::doubles::match_any,
        vec![assistant_text("done", Usage::default())],
    );
    let (runner, _tools, _resources) = harness.build(Vec::new());
    let runner = runner.expect("runner");
    let task = run_child(&runner, Duration::from_secs(10)).await;
    assert_eq!(task.status, TaskStatus::Succeeded, "{}", task.error);

    let requests = harness.provider.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].model, "parent-model");
    assert_eq!(requests[0].thinking, "high");

    let records = diagnostics_records(harness.root.path());
    let started = records
        .iter()
        .find(|record| {
            record["event"] == "operation_started"
                && record["task_id"] == task.id.as_str()
                && record["provider"].is_string()
        })
        .unwrap_or_else(|| panic!("no provider operation of {} in {records:?}", task.id));
    assert_eq!(started["provider"], "openai-compatible");
    assert_eq!(started["model"], "parent-model");
    let operation = started["operation_id"].as_str().expect("operation id");
    assert!(operation.starts_with("op_"), "{operation}");
    assert_ne!(operation, "op_test", "the template default operation id");
}

#[tokio::test]
async fn a_child_runs_on_the_first_configured_sub_agent_model() {
    let harness = Harness::with_runtime(true, |runtime| {
        runtime.subagent_models = vec!["child-model".into(), "other-model".into()];
    });
    harness.provider.add_route(
        otto_subagent::doubles::match_any,
        vec![assistant_text("done", Usage::default())],
    );
    let (runner, _tools, _resources) = harness.build(Vec::new());
    let task = run_child(&runner.expect("runner"), Duration::from_secs(10)).await;
    assert_eq!(task.status, TaskStatus::Succeeded, "{}", task.error);
    assert_eq!(task.model, "child-model");
    assert_eq!(harness.provider.requests()[0].model, "child-model");
}

/// A child whose provider keeps asking for the same `probe {}` call, under a
/// new call id each time (a session refuses a repeated id), with a counter
/// of the probe executions.
fn looping_child(harness: &Harness) -> (Arc<SubagentRunner>, Arc<std::sync::atomic::AtomicUsize>) {
    let steps = (1..=40)
        .map(|index| assistant_tool_call(&format!("call-{index}"), "probe", "{}", Usage::default()))
        .collect();
    harness
        .provider
        .add_route(otto_subagent::doubles::match_any, steps);
    let probe = StubTool::new("probe", otto_core::tool::ToolResult::default());
    let calls = probe.counter();
    let (runner, _tools, _resources) = harness.build(vec![probe.boxed()]);
    (runner.expect("runner"), calls)
}

/// `max_steps = 1` admits one provider call per child turn.
#[tokio::test]
async fn a_child_stops_at_the_parent_step_budget() {
    let harness = Harness::with_runtime(true, |runtime| {
        runtime.budget.max_steps = otto_turn_limits::budget::Limit::from_count(1);
    });
    let (runner, calls) = looping_child(&harness);
    let task = run_child(&runner, Duration::from_secs(10)).await;
    assert_eq!(task.status, TaskStatus::Failed);
    assert!(
        task.error
            .starts_with("budget exceeded: 1 of 1 provider steps"),
        "{}",
        task.error
    );
    assert_eq!(harness.provider.requests().len(), 1);
    assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 1);
}

/// `repeated_calls = 2` stops the child after two identical calls with
/// identical results, before the default of eight.
#[tokio::test]
async fn a_child_stops_at_the_parent_repeated_call_limit() {
    let harness = Harness::with_runtime(true, |runtime| {
        runtime.progress.repeated_calls = 2;
    });
    let (runner, calls) = looping_child(&harness);
    let task = run_child(&runner, Duration::from_secs(10)).await;
    assert_eq!(task.status, TaskStatus::Failed);
    assert_eq!(
        task.error,
        "no progress: the same probe call repeated 2 times in a row"
    );
    assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 2);
}

/// A provider hook that records, for each call, the virtual time since
/// `start` at which the call began and the time at which its cancellation
/// token fired.
fn timed_hook(
    start: tokio::time::Instant,
    began: Arc<Mutex<Vec<Duration>>>,
    cancelled: Arc<Mutex<Vec<Duration>>>,
    honour_cancellation: bool,
) -> Hook {
    Arc::new(move |cancel, _request| {
        let began = Arc::clone(&began);
        let cancelled = Arc::clone(&cancelled);
        Box::pin(async move {
            began.lock().unwrap().push(start.elapsed());
            cancel.cancelled().await;
            cancelled.lock().unwrap().push(start.elapsed());
            if !honour_cancellation {
                std::future::pending::<()>().await;
            }
        })
    })
}

struct Timeline {
    began: Arc<Mutex<Vec<Duration>>>,
    cancelled: Arc<Mutex<Vec<Duration>>>,
    finished: Duration,
}

/// Runs one child whose provider never answers on its own, under paused
/// virtual time; the child ends only through a deadline.
async fn timed_child(configure: impl FnOnce(&mut Runtime), honour_cancellation: bool) -> Timeline {
    let harness = Harness::with_runtime(true, configure);
    harness.provider.add_route(
        otto_subagent::doubles::match_any,
        vec![assistant_text("late", Usage::default())],
    );
    let began = Arc::new(Mutex::new(Vec::new()));
    let cancelled = Arc::new(Mutex::new(Vec::new()));
    let start = tokio::time::Instant::now();
    harness.provider.set_hook(timed_hook(
        start,
        Arc::clone(&began),
        Arc::clone(&cancelled),
        honour_cancellation,
    ));
    let (runner, _tools, _resources) = harness.build(Vec::new());
    let task = run_child(&runner.expect("runner"), Duration::from_secs(1000)).await;
    assert!(task.status.is_final(), "{:?}", task.status);
    Timeline {
        began,
        cancelled,
        finished: start.elapsed(),
    }
}

/// `subagent_timeout = 20s` replaces the 300 s task deadline the template
/// uses by default.
#[tokio::test(start_paused = true)]
async fn the_parent_sub_agent_timeout_bounds_the_child_task() {
    let timeline = timed_child(
        |runtime| runtime.resilience.deadlines.subagent_timeout = Some(Duration::from_secs(20)),
        true,
    )
    .await;
    let first = timeline.cancelled.lock().unwrap()[0];
    assert!(
        first >= Duration::from_secs(20) && first < Duration::from_secs(60),
        "{first:?}"
    );
    assert!(
        timeline.finished < Duration::from_secs(300),
        "{:?}",
        timeline.finished
    );
}

/// `provider_timeout = 10s` stops each provider call long before the 300 s
/// task deadline.
#[tokio::test(start_paused = true)]
async fn the_parent_provider_timeout_bounds_each_child_provider_call() {
    let timeline = timed_child(
        |runtime| runtime.resilience.deadlines.provider_timeout = Some(Duration::from_secs(10)),
        true,
    )
    .await;
    let first = timeline.cancelled.lock().unwrap()[0];
    assert!(
        first >= Duration::from_secs(10) && first < Duration::from_secs(60),
        "{first:?}"
    );
}

/// A provider that ignores cancellation is abandoned only after the parent's
/// 30 s grace, not the template default of 5 s: nothing follows the first call
/// (a retry or the end of the task) before 10 s + 30 s.
#[tokio::test(start_paused = true)]
async fn the_parent_cancellation_grace_bounds_an_unresponsive_child_provider() {
    let timeline = timed_child(
        |runtime| {
            runtime.resilience.deadlines.provider_timeout = Some(Duration::from_secs(10));
            runtime.resilience.deadlines.cancellation_grace = Duration::from_secs(30);
        },
        false,
    )
    .await;
    let began = timeline.began.lock().unwrap().clone();
    let next = began.get(1).copied().unwrap_or(timeline.finished);
    assert!(
        next >= Duration::from_secs(40),
        "{began:?} {:?}",
        timeline.finished
    );
}

/// One-token compaction windows put every request over the hard input limit,
/// so automatic compaction refuses the child's first provider call. The
/// template default (every window zero) disables that check.
#[tokio::test]
async fn a_child_applies_the_parent_compaction_windows() {
    let harness = Harness::with_runtime(true, |runtime| {
        runtime.compaction.auto = true;
        runtime.compaction.hard_input_window = 1;
        runtime.compaction.working_window = 1;
        runtime.compaction.reserve_tokens = 0;
        runtime.compaction.keep_recent_tokens = 1;
    });
    harness.provider.add_route(
        otto_subagent::doubles::match_any,
        vec![assistant_text("done", Usage::default())],
    );
    let (runner, _tools, _resources) = harness.build(Vec::new());
    let task = run_child(&runner.expect("runner"), Duration::from_secs(10)).await;
    assert_eq!(task.status, TaskStatus::Failed);
    assert_eq!(
        task.error,
        "automatic context compaction failed at the hard input limit"
    );
    assert!(harness.provider.requests().is_empty());
}
