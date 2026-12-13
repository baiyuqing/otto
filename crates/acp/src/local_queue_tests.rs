//! Local sessions through the turn scheduler: restore, queue order, cancel,
//! wake turns. The provider is scripted, so no test reaches a live model.

use std::sync::atomic::{AtomicBool, AtomicU8, AtomicUsize};
use std::time::Duration;

use otto_assembly::builder::Runner;
use otto_assembly::fixtures::{builder, initial_runtime};
use otto_controller::turn_queue::QueuedPrompt;
use otto_controller::turn_scheduler::{RunResult, TurnHost};
use otto_core::mailbox::{InMemoryMailbox, PersistError};
use otto_core::model::ToolDefinition;
use otto_core::model::Usage;
use otto_core::tool::ToolResult;
use otto_subagent::doubles::{
    FakeProvider, assistant_text, assistant_tool_call, last_user_text, match_any,
};
use otto_subagent::tasks::Tasks;
use otto_tool::Tool;

use super::*;

const PERSIST_OK: u8 = 0;
const PERSIST_FAILS: u8 = 1;
const PERSIST_UNKNOWN: u8 = 2;
const LIMIT: Duration = Duration::from_secs(20);

/// Holds provider calls while `hold` is set and reports each call's last user
/// text. A held call ignores cancellation, so a cancelled turn stays running
/// until the test releases it.
struct Gate {
    hold: AtomicBool,
    release: Notify,
    started: mpsc::UnboundedSender<String>,
}

impl Gate {
    fn release(&self) {
        self.hold.store(false, Ordering::SeqCst);
        self.release.notify_one();
    }
}

/// A `bash` tool whose result asks for the approval `request_id`, as the
/// shell tool does for a command outside the sandbox. It counts its calls: an
/// allowed approval runs the tool a second time.
struct ApprovalTool {
    request_id: String,
    runs: Arc<AtomicUsize>,
}

#[async_trait::async_trait]
impl Tool for ApprovalTool {
    fn definition(&self) -> ToolDefinition {
        otto_tool::definition(
            "bash",
            "test tool that needs an approval",
            json!({"type": "object", "additionalProperties": false, "properties": {
                "command": {"type": "string"}}, "required": ["command"]}),
        )
    }

    async fn execute(
        &self,
        _arguments: &serde_json::value::RawValue,
        _cancel: &CancellationToken,
    ) -> ToolResult {
        self.runs.fetch_add(1, Ordering::SeqCst);
        ToolResult::error(format!(
            "approval required\nApprove in Otto: /approve {}\nCommand: \"git push\"\nJustification: \"push branch\"",
            self.request_id
        ))
    }
}

#[derive(Default)]
struct Options {
    /// Prompts already in the turn queue journal, as after a restart.
    saved: Vec<QueuedPrompt>,
    /// The scripted provider replies with a tool call first.
    approval_tool: Option<Arc<AtomicUsize>>,
}

struct World {
    controller: Arc<Controller>,
    connection: Arc<Connection>,
    dispatcher: Dispatcher,
    session_id: String,
    workspace: PathBuf,
    provider: Arc<FakeProvider>,
    gate: Arc<Gate>,
    started: mpsc::UnboundedReceiver<String>,
    persist: Arc<AtomicU8>,
    tasks: Arc<Tasks>,
    frames: mpsc::UnboundedReceiver<Value>,
    seen: Vec<Value>,
    next_id: u64,
    _dirs: [tempfile::TempDir; 2],
}

async fn world() -> World {
    world_with(Options::default()).await
}

async fn world_with(options: Options) -> World {
    let workspace_dir = tempfile::tempdir().unwrap();
    let sessions_dir = tempfile::tempdir().unwrap();
    let workspace = workspace_dir.path().canonicalize().unwrap();
    let provider = FakeProvider::new();
    match &options.approval_tool {
        Some(_) => provider.add_route(
            match_any,
            vec![
                assistant_tool_call(
                    "call_1",
                    "bash",
                    r#"{"command":"git push"}"#,
                    Usage::default(),
                ),
                assistant_text("done", Usage::default()),
            ],
        ),
        None => provider.add_route(match_any, vec![assistant_text("answer", Usage::default())]),
    }
    let (started_tx, started) = mpsc::unbounded_channel();
    let gate = Arc::new(Gate {
        hold: AtomicBool::new(false),
        release: Notify::new(),
        started: started_tx,
    });
    let hook_gate = Arc::clone(&gate);
    provider.set_hook(Arc::new(move |_cancel, request| {
        let gate = Arc::clone(&hook_gate);
        let text = last_user_text(request);
        Box::pin(async move {
            let _ = gate.started.send(text);
            while gate.hold.load(Ordering::SeqCst) {
                gate.release.notified().await;
            }
        })
    }));
    let tasks = Arc::new(Tasks::new());
    let persist = Arc::new(AtomicU8::new(PERSIST_OK));
    let journal = Arc::new(InMemoryMailbox::new(None));
    let mode = Arc::clone(&persist);
    journal.set_persist(Box::new(move |_| match mode.load(Ordering::SeqCst) {
        PERSIST_OK => Ok(()),
        PERSIST_FAILS => Err(PersistError::before("disk full")),
        _ => Err(PersistError::unknown("directory sync")),
    }));
    let controller = match &options.approval_tool {
        Some(runs) => {
            let (controller, approvals, _) =
                otto_controller::controller_with_approvals(&workspace, sessions_dir.path()).await;
            let id = controller.info().session_id;
            let tool = ApprovalTool {
                request_id: approvals.request(&id, "git push"),
                runs: Arc::clone(runs),
            };
            let runner = Runner::scripted_with_tools(
                controller.current_session(),
                provider.clone(),
                tasks.clone(),
                vec![Box::new(tool)],
            );
            runner
                .task_control()
                .set_turn_queue_journal(journal.clone());
            let runtime = initial_runtime(controller.builder());
            let info = controller.builder().runtime_info(&runtime);
            assert!(
                controller
                    .replace_runner_if_current(&id, runner, info)
                    .unwrap()
            );
            Arc::new(controller)
        }
        None => {
            let builder = builder(&workspace, sessions_dir.path());
            let runtime = initial_runtime(&builder);
            let session = builder.create_session(&runtime).expect("session");
            let runner = Runner::scripted(session.clone(), provider.clone(), tasks.clone());
            runner
                .task_control()
                .set_turn_queue_journal(journal.clone());
            let info = builder.runtime_info(&runtime);
            Arc::new(Controller::new(builder, true, session, runner, info))
        }
    };
    let queue = controller
        .turn_queue()
        .expect("the session has a turn queue");
    for prompt in &options.saved {
        queue.save(prompt).expect("saved before the restart");
    }
    let session_id = controller.info().session_id;
    let builder = Arc::clone(controller.builder());
    let (out, frames) = mpsc::unbounded_channel();
    let connection = Arc::new(Connection {
        workspace: workspace.clone(),
        backend: Backend::Local(Box::new(Local {
            config: Config {
                runtime: initial_runtime(&builder),
                builder,
                workspace: workspace.clone(),
                sandbox: None,
            },
            sessions: Mutex::new(HashMap::from([(
                session_id.clone(),
                Arc::new(Session::new(Arc::clone(&controller))),
            )])),
        })),
        out,
        pending: Mutex::new(HashMap::new()),
        next_request_id: AtomicU64::new(1),
        client_capabilities: Mutex::new(Value::Null),
        task_stop: CancellationToken::new(),
        notice_stop: CancellationToken::new(),
        watching_notices: Mutex::new(HashMap::new()),
        notice_ready: Mutex::new(HashMap::new()),
    });
    let dispatcher = Dispatcher {
        connection: Arc::clone(&connection),
        scheduling: false,
        tasks: JoinSet::new(),
        stop: connection.task_stop.clone(),
    };
    World {
        controller,
        connection,
        dispatcher,
        session_id,
        workspace,
        provider,
        gate,
        started,
        persist,
        tasks,
        frames,
        seen: Vec::new(),
        next_id: 1,
        _dirs: [workspace_dir, sessions_dir],
    }
}

fn saved(input_id: &str) -> QueuedPrompt {
    QueuedPrompt {
        input_id: input_id.to_string(),
        turn_id: String::new(),
        text: format!("text of {input_id}"),
        channel: None,
        origin: None,
        image_dropped: false,
        input_provenance: None,
    }
}

impl World {
    fn scheduler(&self) -> Arc<LocalScheduler> {
        let Backend::Local(local) = &self.connection.backend else {
            unreachable!()
        };
        Arc::clone(
            local
                .session(&self.session_id)
                .unwrap()
                .scheduler
                .get()
                .expect("the scheduler is open"),
        )
    }

    /// Sends one request through the read loop and returns its id.
    fn send(&mut self, method: &str, params: Value) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        self.dispatcher.handle_line(
            &json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}).to_string(),
        );
        id
    }

    fn prompt(&mut self, text: &str, input_id: Option<&str>) -> u64 {
        let mut params = json!({
            "sessionId": self.session_id,
            "prompt": [{"type": "text", "text": text}],
        });
        if let Some(input_id) = input_id {
            params["_meta"] = json!({"otto": {"inputId": input_id}});
        }
        self.send("session/prompt", params)
    }

    fn queue(&mut self, text: &str, input_id: Option<&str>) -> u64 {
        self.prompt(&format!("/queue {text}"), input_id)
    }

    fn cancel(&mut self) {
        self.dispatcher.handle_line(
            &json!({"jsonrpc": "2.0", "method": "session/cancel",
                "params": {"sessionId": self.session_id}})
            .to_string(),
        );
    }

    fn load(&mut self) -> u64 {
        self.send(
            "session/load",
            json!({"cwd": self.workspace, "sessionId": self.session_id, "mcpServers": []}),
        )
    }

    fn drain(&mut self) {
        while let Ok(frame) = self.frames.try_recv() {
            self.seen.push(frame);
        }
    }

    /// The response to request `id`.
    async fn response(&mut self, id: u64) -> Value {
        tokio::time::timeout(LIMIT, async {
            loop {
                self.drain();
                if let Some(found) = self.seen.iter().find(|frame| {
                    frame["id"] == id
                        && (frame.get("result").is_some() || frame.get("error").is_some())
                }) {
                    return found.clone();
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("a response within the limit")
    }

    /// Whether a `session/update` text contains `needle`.
    fn said(&mut self, needle: &str) -> bool {
        self.drain();
        self.seen.iter().any(|frame| {
            frame
                .pointer("/params/update/content/text")
                .and_then(Value::as_str)
                .is_some_and(|text| text.contains(needle))
        })
    }

    /// The next provider call's last user text.
    async fn next_started(&mut self) -> String {
        tokio::time::timeout(LIMIT, self.started.recv())
            .await
            .expect("a provider call within the limit")
            .expect("the gate is alive")
    }

    /// The last user text of every provider call so far.
    fn requests(&self) -> Vec<String> {
        self.provider
            .requests()
            .iter()
            .map(last_user_text)
            .collect()
    }

    async fn wait_requests(&self, count: usize) {
        tokio::time::timeout(LIMIT, async {
            while self.provider.requests().len() < count {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap_or_else(|_| panic!("{count} provider calls; saw {:?}", self.requests()));
    }

    async fn wait_journal(&self, ids: &[&str]) {
        tokio::time::timeout(LIMIT, async {
            while self.journal_ids() != ids {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap_or_else(|_| panic!("journal {:?}, wanted {ids:?}", self.journal_ids()));
    }

    fn journal_ids(&self) -> Vec<String> {
        self.controller
            .turn_queue()
            .expect("the session has a turn queue")
            .pending()
            .into_iter()
            .map(|prompt| prompt.input_id)
            .collect()
    }

    /// Ends the connection as `serve` does, then closes the controller.
    async fn finish(mut self) {
        self.gate.release();
        self.dispatcher.stop.cancel();
        while self.dispatcher.tasks.join_next().await.is_some() {}
        self.connection.close_schedulers().await;
        self.connection.notice_stop.cancel();
        self.controller.close().unwrap();
    }
}

fn error_text(response: &Value) -> String {
    response["error"]["message"]
        .as_str()
        .unwrap_or_else(|| panic!("an error response, got {response}"))
        .to_string()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn session_load_restores_queued_prompts_and_runs_them_in_order() {
    let mut world = world_with(Options {
        saved: vec![saved("first"), saved("second")],
        ..Options::default()
    })
    .await;
    world.gate.hold.store(true, Ordering::SeqCst);
    let load = world.load();
    let response = world.response(load).await;
    assert_eq!(response["result"]["sessionId"], world.session_id.as_str());
    assert!(world.next_started().await.contains("text of first"));
    // A repeated load reuses the scheduler and does not restore again.
    let again = world.load();
    world.response(again).await;
    world.gate.release();
    world.wait_requests(2).await;
    world.wait_journal(&[]).await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    let requests = world.requests();
    assert_eq!(requests.len(), 2, "{requests:?}");
    assert!(requests[0].contains("text of first"), "{requests:?}");
    assert!(requests[1].contains("text of second"), "{requests:?}");
    world.finish().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn restored_prompts_run_when_the_token_budget_withholds_the_wake() {
    let world = world_with(Options {
        saved: vec![saved("first")],
        ..Options::default()
    })
    .await;
    world
        .controller
        .current_runner()
        .expect("runner")
        .exhaust_root_budget();
    world
        .tasks
        .notifications()
        .push(otto_core::inbox::Notification {
            text: "[task] finished".into(),
            ..Default::default()
        });
    world.connection.open_scheduler(&world.session_id);
    world.wait_requests(1).await;
    assert!(world.requests()[0].contains("text of first"));
    world.wait_journal(&[]).await;
    world.finish().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn more_than_sixteen_saved_prompts_are_all_restored() {
    let ids: Vec<String> = (0..20).map(|index| format!("saved_{index:02}")).collect();
    let world = world_with(Options {
        saved: ids.iter().map(|id| saved(id)).collect(),
        ..Options::default()
    })
    .await;
    world.connection.open_scheduler(&world.session_id);
    world.wait_requests(20).await;
    let requests = world.requests();
    for (request, id) in requests.iter().zip(&ids) {
        assert!(request.contains(&format!("text of {id}")), "{requests:?}");
    }
    world.wait_journal(&[]).await;
    world.finish().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn session_cancel_keeps_the_queue_when_the_journal_cannot_be_cleared() {
    let mut world = world().await;
    world.connection.open_scheduler(&world.session_id);
    world.gate.hold.store(true, Ordering::SeqCst);
    let work = world.prompt("work", None);
    assert!(world.next_started().await.contains("work"));
    for text in ["one", "two"] {
        let id = world.queue(text, None);
        assert!(world.response(id).await.get("result").is_some());
    }
    assert_eq!(world.scheduler().snapshot().waiting.len(), 2);
    assert_eq!(world.journal_ids().len(), 2);

    world.persist.store(PERSIST_FAILS, Ordering::SeqCst);
    world.cancel();
    assert!(world.said("remain pending"));
    assert_eq!(world.scheduler().snapshot().waiting.len(), 2);
    assert_eq!(world.journal_ids().len(), 2);

    world.persist.store(PERSIST_OK, Ordering::SeqCst);
    world.cancel();
    assert!(world.said("Canceled 2 queued follow-up prompt(s)."));
    assert!(world.scheduler().snapshot().waiting.is_empty());
    assert!(world.journal_ids().is_empty());

    world.gate.release();
    let response = world.response(work).await;
    assert_eq!(response["result"]["stopReason"], "cancelled");
    assert_eq!(world.requests().len(), 1, "the queued prompts never ran");
    world.finish().await;
}

/// A journal write with an unknown outcome gets its own notice: the queue may
/// or may not be cleared on disk, which the definite failure notice does not say.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn session_cancel_reports_an_unknown_journal_outcome() {
    let mut world = world().await;
    world.connection.open_scheduler(&world.session_id);
    world.gate.hold.store(true, Ordering::SeqCst);
    let work = world.prompt("work", None);
    assert!(world.next_started().await.contains("work"));
    for text in ["one", "two"] {
        let id = world.queue(text, None);
        assert!(world.response(id).await.get("result").is_some());
    }

    world.persist.store(PERSIST_UNKNOWN, Ordering::SeqCst);
    world.cancel();
    assert!(world.said("unknown durability"));
    assert!(
        !world.said("could not be durably canceled"),
        "the definite-failure notice is not sent for an unknown outcome"
    );
    assert_eq!(world.scheduler().snapshot().waiting.len(), 2);

    world.gate.release();
    let response = world.response(work).await;
    assert_eq!(response["result"]["stopReason"], "cancelled");
    world.finish().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cancel_read_right_after_a_prompt_cancels_that_prompt() {
    let mut world = world().await;
    world.connection.open_scheduler(&world.session_id);
    // No await between the two lines: the prompt task has not run.
    let prompt = world.prompt("work", None);
    world.cancel();
    let response = world.response(prompt).await;
    assert_eq!(response["result"]["stopReason"], "cancelled");
    assert!(
        world.requests().is_empty(),
        "the prompt never reached the model"
    );
    world.finish().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn approvals_in_a_wake_turn_are_denied() {
    let runs = Arc::new(AtomicUsize::new(0));
    let mut world = world_with(Options {
        approval_tool: Some(Arc::clone(&runs)),
        ..Options::default()
    })
    .await;
    world
        .tasks
        .notifications()
        .push(otto_core::inbox::Notification {
            text: "[task] finished".into(),
            ..Default::default()
        });
    world.connection.open_scheduler(&world.session_id);
    // The tool call, then the answer to its approval-required result.
    world.wait_requests(2).await;
    // A denied approval ends the turn. An allowed one resumes it and asks the
    // provider a third time.
    tokio::time::timeout(LIMIT, async {
        while world.scheduler().snapshot().running.is_some() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("the wake turn ends");
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(world.requests().len(), 2, "the approval was denied");
    assert_eq!(runs.load(Ordering::SeqCst), 1);
    world.drain();
    assert!(
        world
            .seen
            .iter()
            .all(|frame| frame["method"] != "session/request_permission"),
        "a wake turn asks the client for nothing"
    );
    world.finish().await;
}

/// After a restart, the wake turn that resumes the session's interrupted turn
/// completes. `run_with_channel` begins the resumed task itself, so the wake
/// step must not begin it again: that failed with "a task is already active",
/// which the scheduler reports through `wake_failed` and retries after 5 s.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_wake_turn_resuming_an_interrupted_turn_completes() {
    use otto_transcript::{Session as _, TURN_CUSTOM_TYPE, TurnRecord, TurnTrigger};

    let world = world().await;
    let session = world.controller.current_session();
    session
        .append(otto_core::model::Message {
            role: otto_core::model::Role::User,
            blocks: vec![otto_core::model::Block::text("an earlier request")],
            created_at: chrono::Utc::now(),
            ..otto_core::model::Message::default()
        })
        .await
        .expect("an earlier request");
    session
        .append_custom(
            TURN_CUSTOM_TYPE,
            &otto_transcript::encode_turn_record(&TurnRecord::started(
                "op_lost",
                TurnTrigger::User,
                1,
                None,
            )),
        )
        .await
        .expect("an interrupted turn");
    world
        .tasks
        .notifications()
        .push(otto_core::inbox::Notification {
            text: "[task] finished".into(),
            ..Default::default()
        });
    let wake = world
        .controller
        .prepare_wake()
        .expect("prepare")
        .expect("a wake claim");
    assert!(wake.resumes_interrupted_turn());
    let host = LocalHost {
        connection: Arc::downgrade(&world.connection),
        controller: Arc::clone(&world.controller),
        session_id: world.session_id.clone(),
        turn: Arc::new(ActiveTurn::default()),
    };

    // The scheduler calls `wake_failed` and retries only for `Error`.
    let result = host.run_wake(wake, CancellationToken::new()).await;
    assert!(
        matches!(result, RunResult::Completed),
        "the wake turn ended with {result:?}"
    );
    assert_eq!(world.requests().len(), 1, "the wake turn reached the model");
    world.finish().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn two_queued_prompts_run_in_order() {
    let mut world = world().await;
    world.connection.open_scheduler(&world.session_id);
    world.gate.hold.store(true, Ordering::SeqCst);
    let first = world.queue("one", None);
    assert!(world.response(first).await.get("result").is_some());
    assert!(world.next_started().await.contains("one"));
    let second = world.queue("two", None);
    assert!(world.response(second).await.get("result").is_some());
    assert_eq!(
        world.journal_ids().len(),
        1,
        "only the waiting prompt is saved"
    );
    world.gate.release();
    world.wait_requests(2).await;
    let requests = world.requests();
    assert!(
        requests[0].contains("one") && requests[1].contains("two"),
        "{requests:?}"
    );
    world.wait_journal(&[]).await;
    world.finish().await;
}

/// While the scheduler is busy but the controller is idle (the gap between two
/// queued prompts), an ordinary prompt waits for the queue to end and then
/// runs. The test holds the scheduler with a claim, as a running turn does.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_prompt_sent_between_queued_prompts_waits_and_then_runs() {
    let mut world = world().await;
    world.connection.open_scheduler(&world.session_id);
    let claim = world
        .scheduler()
        .claim(ClaimRequest {
            kind: ClaimKind::Turn,
            key: None,
            input_id: None,
            handle: Some(()),
        })
        .expect("the session is idle");
    let queued = world.queue("two", None);
    world.response(queued).await;
    let plain = world.prompt("plain", None);
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(
        world.requests().is_empty() && world.seen.iter().all(|frame| frame["id"] != plain),
        "the prompt waits instead of failing with an error"
    );
    drop(claim);
    let response = world.response(plain).await;
    assert_eq!(response["result"]["stopReason"], "end_turn", "{response}");
    let requests = world.requests();
    assert_eq!(requests.len(), 2, "{requests:?}");
    assert!(requests[0].contains("two"), "{requests:?}");
    assert!(requests[1].contains("plain"), "{requests:?}");
    world.finish().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_repeated_queue_input_id_is_accepted_when_the_queue_is_full() {
    let mut world = world().await;
    world.connection.open_scheduler(&world.session_id);
    world.gate.hold.store(true, Ordering::SeqCst);
    let running = world.queue("running", Some("in_running"));
    world.response(running).await;
    assert!(world.next_started().await.contains("running"));
    for index in 0..16 {
        let id = world.queue(&format!("waiting {index}"), Some(&format!("in_{index}")));
        assert!(world.response(id).await.get("result").is_some());
    }
    let overflow = world.queue("overflow", Some("in_overflow"));
    let response = world.response(overflow).await;
    assert_eq!(error_text(&response), "queue is full (16 pending prompts)");
    let repeated = world.queue("waiting 3", Some("in_3"));
    let response = world.response(repeated).await;
    assert!(response.get("result").is_some(), "{response}");
    assert_eq!(world.scheduler().snapshot().waiting.len(), 16);
    world.finish().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn queue_refuses_an_input_id_the_session_already_holds() {
    let mut world = world().await;
    world.connection.open_scheduler(&world.session_id);
    otto_transcript::Session::append_input_if_absent(
        &world.controller.current_session(),
        "in_done",
        otto_assembly::fixtures::user("already delivered"),
    )
    .await
    .unwrap();
    let id = world.queue("rerun", Some("in_done"));
    let response = world.response(id).await;
    assert_eq!(response["error"]["code"], INVALID_PARAMS);
    assert!(world.requests().is_empty());
    world.finish().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_queue_save_with_an_unknown_outcome_still_runs_the_prompt() {
    let mut world = world().await;
    world.connection.open_scheduler(&world.session_id);
    world.gate.hold.store(true, Ordering::SeqCst);
    let first = world.queue("one", None);
    world.response(first).await;
    assert!(world.next_started().await.contains("one"));
    world.persist.store(PERSIST_UNKNOWN, Ordering::SeqCst);
    let second = world.queue("two", Some("in_two"));
    let message = error_text(&world.response(second).await);
    assert!(message.contains("may still run"), "{message}");
    world.persist.store(PERSIST_OK, Ordering::SeqCst);
    world.gate.release();
    world.wait_requests(2).await;
    assert!(world.requests()[1].contains("two"));
    world.finish().await;
}
