//! The task record and the agent `Options` that `Runner::spawn` builds for a
//! child from `Config::template`, observed through provider requests, the
//! child transcript, diagnostics and the task registry.

use super::*;
use otto_turn_limits::budget::BudgetPolicy;
use otto_turn_limits::progress::ProgressPolicy;

/// A counter-backed operation id generator: `op_child_1`, `op_child_2`, ...
fn counter_operation_ids()
-> Arc<dyn Fn() -> Result<otto_core::model::OperationId, String> + Send + Sync> {
    let next = Arc::new(AtomicUsize::new(0));
    Arc::new(move || {
        otto_core::model::OperationId::new(format!(
            "op_child_{}",
            next.fetch_add(1, Ordering::SeqCst) + 1
        ))
        .map_err(|error| error.to_string())
    })
}

/// A counter-backed identifier generator: `"{prefix}1"`, `"{prefix}2"`, ...
fn counter_ids(prefix: &'static str) -> Arc<dyn Fn() -> String + Send + Sync> {
    let next = Arc::new(AtomicUsize::new(0));
    Arc::new(move || format!("{prefix}{}", next.fetch_add(1, Ordering::SeqCst) + 1))
}

async fn start_one(runner: &Arc<Runner>, prompt: &str) -> Task {
    runner
        .start(StartRequest {
            prompt: prompt.into(),
            ..StartRequest::default()
        })
        .await
        .expect("start succeeds")
}

#[tokio::test]
async fn the_task_record_keeps_the_trimmed_description_and_the_creation_time() {
    let provider = FakeProvider::new();
    provider.add_route(match_any, vec![assistant_text("done", Usage::default())]);
    let tasks = Arc::new(Tasks::new());
    let mut config = test_config(&provider, &tasks, Vec::new());
    config.template.now = Arc::new(base);
    let (runner, _) = runner(config);

    let task = runner
        .start(StartRequest {
            prompt: "go".into(),
            description: "  inspect the logs  ".into(),
            ..StartRequest::default()
        })
        .await
        .expect("start succeeds");
    assert_eq!(task.description, "inspect the logs");
    assert_eq!(task.created_at, Some(base()));

    let finished = wait_final(&tasks, &task.id).await;
    assert_eq!(finished.description, "inspect the logs");
    assert_eq!(finished.created_at, Some(base()));
}

#[tokio::test]
async fn the_completion_notification_id_names_the_task_and_its_attempt() {
    let provider = FakeProvider::new();
    provider.add_route(match_any, vec![assistant_text("done", Usage::default())]);
    let tasks = Arc::new(Tasks::new());
    let (runner, _) = runner(test_config(&provider, &tasks, Vec::new()));

    let task = start_one(&runner, "go").await;
    let finished = wait_final(&tasks, &task.id).await;
    assert!(!finished.attempt_id.is_empty(), "spawn records an attempt");
    let notices = tasks.notifications().snapshot();
    assert_eq!(notices.len(), 1, "{notices:?}");
    assert_eq!(
        notices[0].id,
        format!("child-result:t1:{}", finished.attempt_id)
    );
}

#[tokio::test]
async fn the_child_request_carries_the_template_thinking_setting() {
    let provider = FakeProvider::new();
    provider.add_route(match_any, vec![assistant_text("done", Usage::default())]);
    let tasks = Arc::new(Tasks::new());
    let mut config = test_config(&provider, &tasks, Vec::new());
    config.template.thinking = "high".into();
    let (runner, _) = runner(config);

    let task = start_one(&runner, "go").await;
    wait_final(&tasks, &task.id).await;
    let requests = provider.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].thinking, "high");
}

/// One `Diagnostics::start` call: task, kind, operation id, provider, model.
type Started = (String, String, String, String, String);

/// Records every observation start of the task sink it hands out.
struct RecordingDiagnostics {
    task_id: String,
    started: Arc<Mutex<Vec<Started>>>,
}

impl otto_core::diagnostics::Diagnostics for RecordingDiagnostics {
    fn start(
        &self,
        kind: otto_core::diagnostics::Kind,
        operation_id: &str,
        _tool: Option<&str>,
        provider: &str,
        model: &str,
    ) -> Arc<dyn otto_core::diagnostics::Observer> {
        let kind = serde_json::to_value(kind).expect("kind serializes");
        self.started.lock().expect("lock").push((
            self.task_id.clone(),
            kind.as_str().unwrap_or_default().to_string(),
            operation_id.to_string(),
            provider.to_string(),
            model.to_string(),
        ));
        Arc::new(otto_core::diagnostics::Noop)
    }

    fn for_task(&self, task_id: &str) -> Option<Arc<dyn otto_core::diagnostics::Diagnostics>> {
        Some(Arc::new(Self {
            task_id: task_id.to_string(),
            started: Arc::clone(&self.started),
        }))
    }
}

#[tokio::test]
async fn child_diagnostics_are_bound_to_the_task_and_use_the_template_identities() {
    let provider = FakeProvider::new();
    provider.add_route(match_any, vec![assistant_text("done", Usage::default())]);
    let tasks = Arc::new(Tasks::new());
    let started = Arc::new(Mutex::new(Vec::new()));
    let mut config = test_config(&provider, &tasks, Vec::new());
    config.template.diagnostics = Some(Arc::new(RecordingDiagnostics {
        task_id: "parent".into(),
        started: Arc::clone(&started),
    }));
    config.template.provider_name = "fake-provider".into();
    config.template.model = "test-model".into();
    config.template.new_operation_id = counter_operation_ids();
    let (runner, _) = runner(config);

    let task = start_one(&runner, "go").await;
    assert_eq!(
        wait_final(&tasks, &task.id).await.status,
        TaskStatus::Succeeded
    );

    let started = started.lock().expect("lock").clone();
    let provider_calls: Vec<&Started> = started
        .iter()
        .filter(|(_, kind, ..)| kind == "provider")
        .collect();
    assert_eq!(provider_calls.len(), 1, "{started:?}");
    let (task_id, _, operation_id, provider_name, model) = provider_calls[0];
    assert_eq!(task_id, "t1");
    assert!(
        operation_id.starts_with("op_child_"),
        "the operation id comes from the template generator: {started:?}"
    );
    assert_eq!(provider_name, "fake-provider");
    assert_eq!(model, "test-model");
    assert!(
        started.iter().all(|(task_id, ..)| task_id == "t1"),
        "{started:?}"
    );
}

#[tokio::test]
async fn a_file_backed_child_uses_its_file_stem_cache_key_and_records_the_version() {
    let dir = tempfile::tempdir().expect("dir");
    let parent_path = dir.path().join("parent.jsonl");
    let provider = FakeProvider::new();
    provider.add_route(match_any, vec![assistant_text("done", Usage::default())]);
    let tasks = Arc::new(Tasks::new());
    let mut config = test_config(&provider, &tasks, Vec::new());
    let parent = parent_path.clone();
    config.child_session = Some(Arc::new(move |task_id: &str, _session_id: &str| {
        Ok(Some(child_store(&parent, task_id, None)))
    }));
    let (runner, _) = runner(config);

    let task = start_one(&runner, "go").await;
    assert_eq!(
        wait_final(&tasks, &task.id).await.status,
        TaskStatus::Succeeded
    );

    let requests = provider.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].cache_key, "t1-child");

    let path = dir.path().join("parent").join("t1-child.jsonl");
    let entries = read_custom_entries(&path);
    let capabilities = entries
        .iter()
        .find(|(custom_type, _)| custom_type == otto_transcript::CAPABILITIES_CUSTOM_TYPE)
        .map(|(_, data)| data.clone())
        .unwrap_or_else(|| panic!("no capabilities entry: {entries:?}"));
    assert_eq!(capabilities["version"], env!("CARGO_PKG_VERSION"));
}

#[tokio::test]
async fn child_message_ids_come_from_the_template_generator() {
    let provider = FakeProvider::new();
    provider.add_route(match_any, vec![assistant_text("done", Usage::default())]);
    let tasks = Arc::new(Tasks::new());
    let mut config = test_config(&provider, &tasks, Vec::new());
    config.template.new_id = counter_ids("msg-");
    let (runner, _) = runner(config);

    let task = start_one(&runner, "go").await;
    assert_eq!(
        wait_final(&tasks, &task.id).await.status,
        TaskStatus::Succeeded
    );
    let ids: Vec<String> = tasks
        .history("t1")
        .expect("history")
        .into_iter()
        .map(|message| message.id)
        .collect();
    assert_eq!(ids, vec!["msg-1".to_string(), "msg-2".to_string()]);
}

#[tokio::test]
async fn a_child_stops_on_the_template_progress_policy() {
    let provider = FakeProvider::new();
    provider.add_route(
        match_any,
        vec![
            assistant_tool_call("c1", "read", "{}", Usage::default()),
            assistant_tool_call("c2", "read", "{}", Usage::default()),
            assistant_tool_call("c3", "read", "{}", Usage::default()),
            assistant_text("done", Usage::default()),
        ],
    );
    let tasks = Arc::new(Tasks::new());
    let mut config = test_config(&provider, &tasks, vec![stub("read")]);
    config.template.new_operation_id = counter_operation_ids();
    config.template.progress = ProgressPolicy {
        repeated_calls: 2,
        consecutive_failures: 0,
    };
    let (runner, _) = runner(config);

    let task = start_one(&runner, "go").await;
    let finished = wait_final(&tasks, &task.id).await;
    assert_eq!(finished.status, TaskStatus::Failed, "{finished:?}");
    assert_eq!(
        finished.error,
        "no progress: the same read call repeated 2 times in a row"
    );
}

/// One assistant response that calls `read` `count` times in one batch.
fn many_read_calls(count: usize) -> RouteStep {
    RouteStep::Reply(Box::new(Response {
        message: Message {
            role: Role::Assistant,
            finish_reason: Some(FinishReason::ToolCalls),
            usage: Some(Usage::default()),
            blocks: (1..=count)
                .map(|index| Block {
                    block_type: BlockType::ToolCall,
                    tool_call_id: format!("call-{index}"),
                    tool_name: "read".into(),
                    arguments: Some(raw("{}")),
                    ..Block::default()
                })
                .collect(),
            ..Message::default()
        },
        cached_input_tokens_present: true,
        remote_compaction: None,
    }))
}

#[tokio::test]
async fn a_child_admits_at_most_sixty_four_tool_calls() {
    let provider = FakeProvider::new();
    provider.add_route(
        match_any,
        vec![
            many_read_calls(65),
            assistant_text("done", Usage::default()),
        ],
    );
    let tasks = Arc::new(Tasks::new());
    let read = StubTool::new("read", ToolResult::default());
    let calls = read.counter();
    let mut config = test_config(&provider, &tasks, vec![read.boxed()]);
    config.template.new_operation_id = counter_operation_ids();
    config.template.progress = ProgressPolicy::disabled();
    config.template.budget = BudgetPolicy::unlimited();
    let (runner, _) = runner(config);

    let task = start_one(&runner, "go").await;
    let finished = wait_final(&tasks, &task.id).await;
    assert_eq!(finished.status, TaskStatus::Failed, "{finished:?}");
    assert_eq!(
        finished.error,
        "tool-call limit reached (64); remaining calls were not started"
    );
    assert_eq!(calls.load(Ordering::SeqCst), 64);
}

/// Reports a fixed serialized size for every request.
struct FixedSizer;

impl RequestSizer for FixedSizer {
    fn serialized_request_size(&self, _request: &Request) -> Result<usize, ProviderError> {
        Ok(100)
    }
}

#[tokio::test]
async fn an_inherited_child_over_the_template_working_window_compacts_first() {
    let parent: Vec<Message> = (0..6)
        .flat_map(|index| {
            [
                user_message(
                    &format!("u{index}"),
                    &format!("question {index} ").repeat(20),
                ),
                assistant_message(&format!("a{index}"), &format!("answer {index} ").repeat(20)),
            ]
        })
        .collect();
    let provider = FakeProvider::new();
    provider.add_route(match_any, vec![assistant_text("summary", Usage::default())]);
    let tasks = Arc::new(Tasks::new());
    let mut config = test_config(&provider, &tasks, Vec::new());
    config.parent_session = Some(Arc::new(move || parent.clone()));
    config.template.compaction = CompactionSettings {
        auto: true,
        hard_input_window: 1_000_000,
        working_window: 10,
        reserve_tokens: 0,
        keep_recent_tokens: 0,
    };
    config.template.request_sizer = Some(Arc::new(FixedSizer));
    let (runner, _) = runner(config);

    let task = runner
        .start(StartRequest {
            prompt: "delegated task".into(),
            context: "inherit".into(),
            ..StartRequest::default()
        })
        .await
        .expect("start succeeds");
    wait_final(&tasks, &task.id).await;

    // The first provider call is the compaction summary request; the child's
    // own prompt follows in the second.
    let requests = provider.requests();
    assert_eq!(requests.len(), 2);
    assert!(
        last_user_text(&requests[0]).starts_with("You are a context summarization assistant."),
        "{}",
        last_user_text(&requests[0])
    );
    assert_eq!(last_user_text(&requests[1]), "delegated task");
}

#[tokio::test]
async fn a_finished_tool_call_returns_the_child_to_the_provider_phase() {
    let provider = FakeProvider::new();
    provider.add_route(
        match_any,
        vec![
            assistant_tool_call("c1", "read", "{}", Usage::default()),
            assistant_text("done", Usage::default()),
        ],
    );
    let tasks = Arc::new(Tasks::new());
    let phases = Arc::new(Mutex::new(Vec::new()));
    let hook_tasks = Arc::clone(&tasks);
    let hook_phases = Arc::clone(&phases);
    provider.set_hook(Arc::new(move |_cancel, _request| {
        let phase = hook_tasks.activity("t1").unwrap_or("missing");
        hook_phases.lock().expect("lock").push(phase);
        Box::pin(async {})
    }));
    let (runner, _) = runner(test_config(&provider, &tasks, vec![stub("read")]));

    let task = start_one(&runner, "go").await;
    let finished = wait_final(&tasks, &task.id).await;
    assert_eq!(finished.status, TaskStatus::Succeeded);
    assert_eq!(finished.tool_calls, 1);
    assert_eq!(
        *phases.lock().expect("lock"),
        vec!["provider_or_runtime", "provider_or_runtime"]
    );
}

#[tokio::test]
async fn a_workspace_writer_with_bash_gets_the_research_directory() {
    let dir = tempfile::tempdir().expect("dir");
    let provider = FakeProvider::new();
    provider.add_route(match_any, vec![assistant_text("done", Usage::default())]);
    let tasks = Arc::new(Tasks::new());
    let (runner, _) = runner(test_config(&provider, &tasks, vec![stub("bash")]));
    runner.bind_scratch_root(
        otto_fs::root::Root::open(dir.path()).expect("root"),
        "session-x",
    );

    let task = start_one(&runner, "go").await;
    wait_final(&tasks, &task.id).await;
    let requests = provider.requests();
    assert_eq!(requests.len(), 1);
    assert!(
        requests[0]
            .system_prompt
            .contains("\n<research_workspace>Use "),
        "{}",
        requests[0].system_prompt
    );
}
