//! Turn failures, the OSC 7501 program status of cancelled turns, approval
//! display in the idle loop, and wake turns after a turn. Providers are
//! scripted in this file; no request leaves the process.

use super::*;

/// One scripted provider step: reply text, or a provider error.
type Step = Box<dyn Fn(usize) -> Result<String, ProviderError> + Send + Sync>;

/// Like [`ScriptedProvider`], but a step can fail with any
/// [`ProviderError`], including [`ProviderError::Cancelled`].
struct OutcomeProvider {
    step: Step,
    calls: Mutex<usize>,
}

impl OutcomeProvider {
    fn new(
        step: impl Fn(usize) -> Result<String, ProviderError> + Send + Sync + 'static,
    ) -> Arc<Self> {
        Arc::new(Self {
            step: Box::new(step),
            calls: Mutex::new(0),
        })
    }
}

#[async_trait::async_trait]
impl Provider for OutcomeProvider {
    async fn complete(
        &self,
        _request: &ProviderRequest,
        emit: StreamSink<'_>,
        _control: &dyn otto_core::operation::OperationControl,
    ) -> otto_core::provider::ProviderSettlement {
        let call = {
            let mut calls = self.calls.lock().expect("calls");
            *calls += 1;
            *calls
        };
        let text = match (self.step)(call) {
            Ok(text) => text,
            Err(error) => {
                return otto_core::provider::ProviderSettlement::failed(
                    error,
                    0,
                    EffectCertainty::NotStarted,
                );
            }
        };
        emit(StreamEvent::TextDelta { text: text.clone() });
        otto_core::provider::ProviderSettlement::succeeded(
            ProviderResponse {
                message: Message {
                    role: Role::Assistant,
                    finish_reason: Some(FinishReason::Stop),
                    blocks: vec![Block {
                        block_type: BlockType::Text,
                        text,
                        ..Block::default()
                    }],
                    ..Message::default()
                },
                cached_input_tokens_present: false,
                remote_compaction: None,
            },
            0,
        )
    }
}

fn outcome_controller(
    workspace: &Path,
    sessions: &Path,
    provider: Arc<OutcomeProvider>,
    tasks: Arc<Tasks>,
) -> Controller {
    let builder = otto_assembly::fixtures::builder(workspace, sessions);
    let runtime = otto_assembly::fixtures::initial_runtime(&builder);
    let session = builder.create_session(&runtime).expect("session");
    let info = builder.runtime_info(&runtime);
    let runner = Runner::scripted(
        session.clone(),
        provider as Arc<dyn Provider + Send + Sync>,
        tasks,
    );
    Controller::new(builder, true, session, runner, info)
}

fn status_repl<'a>(controller: &'a Controller) -> (Repl<'a>, Buffer, Buffer) {
    let stdout = Buffer::default();
    let stderr = Buffer::default();
    let repl = Repl::with_program_status(
        controller,
        Box::new(stdout.clone()),
        Box::new(stderr.clone()),
    );
    (repl, stdout, stderr)
}

/// The `state=` values of the OSC 7501 records in `output`, in order.
fn states(output: &str) -> Vec<&str> {
    output
        .split("\u{1b}]7501;state=")
        .skip(1)
        .map(|record| record.split(':').next().expect("state"))
        .collect()
}

fn cancelled_after_first(call: usize) -> Result<String, ProviderError> {
    if call > 1 {
        Err(ProviderError::Cancelled)
    } else {
        Ok("first".into())
    }
}

#[tokio::test]
async fn a_one_shot_turn_cancelled_by_the_provider_reports_idle() {
    let workspace = tempfile::tempdir().expect("workspace");
    let sessions = tempfile::tempdir().expect("sessions");
    let provider = OutcomeProvider::new(|_| Err(ProviderError::Cancelled));
    let controller = outcome_controller(
        workspace.path(),
        sessions.path(),
        provider,
        Arc::new(Tasks::new()),
    );
    let (mut repl, stdout, _) = status_repl(&controller);

    let result = repl.run_once("go", &CancellationToken::new()).await;

    assert!(result.is_err(), "{result:?}");
    assert_eq!(states(&stdout.text()), ["idle", "working", "idle"]);
}

#[tokio::test]
async fn an_interactive_turn_cancelled_by_the_provider_reports_idle() {
    let workspace = tempfile::tempdir().expect("workspace");
    let sessions = tempfile::tempdir().expect("sessions");
    let provider = OutcomeProvider::new(|_| Err(ProviderError::Cancelled));
    let controller = outcome_controller(
        workspace.path(),
        sessions.path(),
        provider,
        Arc::new(Tasks::new()),
    );
    let (mut repl, stdout, _) = status_repl(&controller);

    let result = repl
        .run(Cursor::new(b"go\n".to_vec()), &CancellationToken::new())
        .await;

    assert!(result.is_ok(), "{result:?}");
    assert_eq!(states(&stdout.text()), ["idle", "working", "idle"]);
}

#[tokio::test]
async fn a_wake_turn_cancelled_by_the_provider_reports_idle() {
    let workspace = tempfile::tempdir().expect("workspace");
    let sessions = tempfile::tempdir().expect("sessions");
    let tasks = Arc::new(Tasks::new());
    let pushed = Arc::clone(&tasks);
    let provider = OutcomeProvider::new(move |call| {
        if call == 1 {
            // Pushed after the turn drained the inbox, so it waits for a wake.
            pushed.notifications().push(Notification {
                task_id: "t1".to_string(),
                kind: Some(otto_core::inbox::NotificationKind::TaskReport),
                text: "progress".to_string(),
                ..Notification::default()
            });
        }
        cancelled_after_first(call)
    });
    let controller = outcome_controller(workspace.path(), sessions.path(), provider, tasks);
    let (mut repl, stdout, _) = status_repl(&controller);

    let result = repl.run_once("go", &CancellationToken::new()).await;

    assert!(result.is_err(), "{result:?}");
    assert_eq!(
        states(&stdout.text()),
        ["idle", "working", "done", "working", "idle"]
    );
}

#[tokio::test]
async fn a_failed_one_shot_turn_prints_its_error_once() {
    let workspace = tempfile::tempdir().expect("workspace");
    let sessions = tempfile::tempdir().expect("sessions");
    let provider = ScriptedProvider::new(|_| Err("synthetic provider outage".to_string()));
    let controller = scripted_controller(
        workspace.path(),
        sessions.path(),
        provider,
        Arc::new(Tasks::new()),
    );
    let (mut repl, _, stderr) = repl_buffers(&controller);

    let result = repl.run_once("go", &CancellationToken::new()).await;

    assert!(result.is_err(), "{result:?}");
    assert_eq!(
        stderr.text().matches("synthetic provider outage").count(),
        1,
        "{}",
        stderr.text()
    );
}

#[tokio::test]
async fn a_failed_interactive_turn_prints_its_error_once() {
    let workspace = tempfile::tempdir().expect("workspace");
    let sessions = tempfile::tempdir().expect("sessions");
    let provider = ScriptedProvider::new(|_| Err("synthetic provider outage".to_string()));
    let controller = scripted_controller(
        workspace.path(),
        sessions.path(),
        provider,
        Arc::new(Tasks::new()),
    );
    let (mut repl, _, stderr) = repl_buffers(&controller);

    let result = repl
        .run(Cursor::new(b"go\n".to_vec()), &CancellationToken::new())
        .await;

    assert!(result.is_ok(), "{result:?}");
    assert_eq!(
        stderr.text().matches("synthetic provider outage").count(),
        1,
        "{}",
        stderr.text()
    );
}

#[tokio::test]
async fn a_failed_wake_turn_prints_its_error_once() {
    let workspace = tempfile::tempdir().expect("workspace");
    let sessions = tempfile::tempdir().expect("sessions");
    let tasks = Arc::new(Tasks::new());
    let pushed = Arc::clone(&tasks);
    let provider = ScriptedProvider::new(move |call| {
        if call > 1 {
            return Err("synthetic wake outage".to_string());
        }
        pushed.notifications().push(Notification {
            task_id: "t1".to_string(),
            kind: Some(otto_core::inbox::NotificationKind::TaskReport),
            text: "progress".to_string(),
            ..Notification::default()
        });
        Ok("ok".to_string())
    });
    let controller = scripted_controller(
        workspace.path(),
        sessions.path(),
        provider,
        Arc::clone(&tasks),
    );
    let (mut repl, _, stderr) = repl_buffers(&controller);

    let result = repl.run_once("go", &CancellationToken::new()).await;

    assert!(result.is_err(), "{result:?}");
    assert_eq!(
        stderr.text().matches("synthetic wake outage").count(),
        1,
        "{}",
        stderr.text()
    );
}

/// Stdin that delivers `text`, then stays open until the test drops the
/// sender, which reports end of input.
struct TextThenPipe {
    text: Option<Vec<u8>>,
    release: std::sync::mpsc::Receiver<()>,
}

impl Read for TextThenPipe {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        if let Some(text) = self.text.take() {
            buffer[..text.len()].copy_from_slice(&text);
            return Ok(text.len());
        }
        let _ = self.release.recv();
        Ok(0)
    }
}

#[tokio::test]
async fn a_notification_pushed_during_a_turn_wakes_the_loop_after_it() {
    let workspace = tempfile::tempdir().expect("workspace");
    let sessions = tempfile::tempdir().expect("sessions");
    let tasks = Arc::new(Tasks::new());
    let pushed = Arc::clone(&tasks);
    let provider = ScriptedProvider::new(move |call| {
        if call == 1 {
            pushed.notifications().push(Notification {
                task_id: "t1".to_string(),
                text: "[task-notification] task t1 succeeded".to_string(),
                ..Notification::default()
            });
            return Ok("prompt reply".to_string());
        }
        Ok("wake reply".to_string())
    });
    let controller = scripted_controller(
        workspace.path(),
        sessions.path(),
        Arc::clone(&provider),
        tasks,
    );
    let (mut repl, stdout, _) = repl_buffers(&controller);
    let (sender, release) = std::sync::mpsc::channel::<()>();
    let input = TextThenPipe {
        text: Some(b"go\n".to_vec()),
        release,
    };

    let driver = async {
        let woke =
            tokio::time::timeout(std::time::Duration::from_secs(10), provider.wait_calls(2)).await;
        drop(sender);
        woke.expect("the signal raised during the turn must start a wake turn");
    };
    let cancel = CancellationToken::new();
    let (result, ()) = tokio::join!(repl.run(std::io::BufReader::new(input), &cancel), driver);

    result.expect("run");
    assert_eq!(provider.roles(), vec![Role::User, Role::Context]);
    let text = stdout.text();
    assert!(text.contains("prompt reply"), "{text}");
    assert!(text.contains("wake reply"), "{text}");
}

/// The approval poll runs on a 500 ms interval; the paused clock advances
/// it without waiting.
#[tokio::test(start_paused = true)]
async fn the_idle_loop_shows_a_pending_approval_once() {
    let workspace = tempfile::tempdir().expect("workspace");
    let sessions = tempfile::tempdir().expect("sessions");
    let controller = controller(workspace.path(), sessions.path()).await;
    let service = controller.approval_service();
    service
        .set_mode(&controller.approval_scope(), ApprovalMode::Manual)
        .expect("mode");
    let request = service
        .create(otto_approval::Proposal {
            kind: otto_core::approval::Kind::Confirmation,
            authority: otto_core::approval::Authority::Consent,
            scope: controller.approval_scope(),
            subject: otto_core::approval::Subject {
                tool_call_id: "call-1".into(),
                source: "conversation".into(),
                id: "operation-1".into(),
                version: "v1".into(),
                details: "Synthetic details".into(),
            },
            title: "Review".into(),
            reason: "Before proceeding".into(),
            persistent: false,
            blocking: true,
            expires_at: None,
        })
        .expect("create");
    let (mut repl, stdout, _) = repl_buffers(&controller);
    let (sender, receiver) = std::sync::mpsc::channel::<()>();

    let driver = async {
        let shown = tokio::time::timeout(std::time::Duration::from_secs(10), async {
            while !stdout.text().contains("[approval]") {
                tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            }
        })
        .await;
        if shown.is_ok() {
            // Four more polls of the same pending request.
            tokio::time::sleep(std::time::Duration::from_secs(2)).await;
        }
        drop(sender);
        shown.expect("the pending approval is shown");
    };
    let cancel = CancellationToken::new();
    let (result, ()) = tokio::join!(
        repl.run(std::io::BufReader::new(Pipe(receiver)), &cancel),
        driver
    );

    result.expect("run");
    let text = stdout.text();
    let id = &request.id;
    let card = format!(
        "\n[approval] Review ({id}) Pending\nSynthetic details\nReview: HumanRequired\nApprove in Otto: /approve {id}\nReject: /deny {id} [feedback]\nWithdraw: /withdraw {id}\n"
    );
    assert_eq!(text.matches(&card).count(), 1, "{text}");
    assert_eq!(text.matches("[approval]").count(), 1, "{text}");
}

/// A structured summary with every heading the summary format requires
/// (`otto_compaction::summary_validate::REQUIRED_SUMMARY_HEADINGS`).
fn structured_summary() -> String {
    [
        "## Goal",
        "## Constraints & Preferences",
        "## Observations",
        "## Progress",
        "### Done",
        "### In Progress",
        "### Blocked",
        "## Key Decisions",
        "## Next Steps",
        "## Critical Context",
    ]
    .iter()
    .map(|heading| format!("{heading}\nNone.\n"))
    .collect::<Vec<_>>()
    .join("\n")
}

/// Three long turns, so the transcript has a prefix to compact.
async fn seed_turns(controller: &Controller) {
    for index in 0..3 {
        let session = controller.current_session();
        session
            .append(user(&format!("{index} {}", "x".repeat(80_000))))
            .await
            .expect("user");
        session
            .append(Message {
                role: Role::Assistant,
                finish_reason: Some(FinishReason::Stop),
                blocks: vec![Block {
                    block_type: BlockType::Text,
                    text: format!("answer {index}"),
                    ..Block::default()
                }],
                created_at: chrono::Utc::now(),
                ..Message::default()
            })
            .await
            .expect("assistant");
    }
}

#[tokio::test]
async fn a_compaction_with_a_checkpoint_prints_one_line() {
    let workspace = tempfile::tempdir().expect("workspace");
    let sessions = tempfile::tempdir().expect("sessions");
    let provider = OutcomeProvider::new(|_| Ok(structured_summary()));
    let controller = outcome_controller(
        workspace.path(),
        sessions.path(),
        provider,
        Arc::new(Tasks::new()),
    );
    seed_turns(&controller).await;

    let (stdout, stderr, result) = session("/compact\n/exit\n", &controller).await;

    assert!(result.is_ok(), "{result:?} {stderr}");
    assert_eq!(
        stdout.matches("\n[context] compacted").count(),
        1,
        "{stdout}"
    );
}

#[tokio::test]
async fn a_compaction_cancelled_by_the_provider_is_not_a_command_error() {
    let workspace = tempfile::tempdir().expect("workspace");
    let sessions = tempfile::tempdir().expect("sessions");
    let provider = OutcomeProvider::new(|_| Err(ProviderError::Cancelled));
    let controller = outcome_controller(
        workspace.path(),
        sessions.path(),
        provider,
        Arc::new(Tasks::new()),
    );
    seed_turns(&controller).await;
    let (mut repl, stdout, stderr) = status_repl(&controller);

    let result = repl
        .run(
            Cursor::new(b"/compact\n/exit\n".to_vec()),
            &CancellationToken::new(),
        )
        .await;

    assert!(result.is_ok(), "{result:?} {}", stderr.text());
    assert_eq!(states(&stdout.text()), ["idle", "working", "idle"]);
    assert!(!stdout.text().contains("[context]"), "{}", stdout.text());
    assert_eq!(
        stderr.text(),
        "provider call was cancelled\n",
        "only the agent's error event is printed; the command adds no error line"
    );
}
