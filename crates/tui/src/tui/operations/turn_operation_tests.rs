//! Wake and `/compact` operations, and the progress lines of `/login` and
//! `/mcp login`, driven against a TestBackend.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use crossterm::event::KeyCode;
use otto_core::model::{Block, BlockType, EffectCertainty, FinishReason, Message, Role};
use otto_core::operation::OperationControl;
use otto_core::provider::{
    Provider, ProviderError, ProviderSettlement, Request as ProviderRequest,
    Response as ProviderResponse, StreamEvent, StreamSink,
};
use ratatui::backend::TestBackend;

use super::*;
use crate::tui::entries::EntryKind;

/// What the provider does on one call.
#[derive(Clone)]
enum Step {
    Reply(String),
    /// Waits for the operation's cancellation and reports it.
    WaitForCancel,
}

/// Answers call `n` (from 1) with `steps[n - 1]`; later calls repeat the last step.
struct Scripted {
    steps: Vec<Step>,
    calls: Mutex<usize>,
    /// Notified when a call starts waiting for cancellation.
    waiting: tokio::sync::Notify,
}

impl Scripted {
    fn new(steps: Vec<Step>) -> Arc<Self> {
        Arc::new(Self {
            steps,
            calls: Mutex::new(0),
            waiting: tokio::sync::Notify::new(),
        })
    }

    fn calls(&self) -> usize {
        *self.calls.lock().unwrap()
    }
}

#[async_trait::async_trait]
impl Provider for Scripted {
    async fn complete(
        &self,
        _request: &ProviderRequest,
        emit: StreamSink<'_>,
        control: &dyn OperationControl,
    ) -> ProviderSettlement {
        let step = {
            let mut calls = self.calls.lock().unwrap();
            *calls += 1;
            self.steps[(*calls - 1).min(self.steps.len() - 1)].clone()
        };
        let text = match step {
            Step::Reply(text) => text,
            Step::WaitForCancel => {
                self.waiting.notify_one();
                control.cancellation_token().cancelled().await;
                return ProviderSettlement::failed(
                    ProviderError::Cancelled,
                    1,
                    EffectCertainty::NotStarted,
                );
            }
        };
        emit(StreamEvent::TextDelta { text: text.clone() });
        ProviderSettlement::succeeded(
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
            1,
        )
    }
}

struct Fixture {
    controller: Arc<Controller>,
    tasks: Arc<otto_subagent::tasks::Tasks>,
    _dirs: (tempfile::TempDir, tempfile::TempDir),
}

fn scripted_controller(provider: &Arc<Scripted>) -> Fixture {
    let workspace = tempfile::tempdir().expect("workspace");
    let sessions = tempfile::tempdir().expect("sessions");
    let tasks = Arc::new(otto_subagent::tasks::Tasks::new());
    let builder = otto_assembly::fixtures::builder(workspace.path(), sessions.path());
    let runtime = otto_assembly::fixtures::initial_runtime(&builder);
    let session = builder.create_session(&runtime).expect("session");
    let info = builder.runtime_info(&runtime);
    let runner = otto_assembly::builder::Runner::scripted(
        session.clone(),
        Arc::clone(provider) as Arc<dyn Provider + Send + Sync>,
        Arc::clone(&tasks),
    );
    Fixture {
        controller: Arc::new(Controller::new(builder, true, session, runner, info)),
        tasks,
        _dirs: (workspace, sessions),
    }
}

fn terminal() -> Terminal<TestBackend> {
    Terminal::new(TestBackend::new(80, 24)).expect("terminal")
}

fn screen(terminal: &Terminal<TestBackend>) -> String {
    let buffer = terminal.backend().buffer();
    (0..buffer.area.height)
        .map(|y| {
            (0..buffer.area.width)
                .filter_map(|x| buffer.cell((x, y)))
                .map(|cell| cell.symbol())
                .collect::<String>()
                + "\n"
        })
        .collect()
}

/// The OSC 7501 records queued since the last flush.
fn status_records(app: &mut App) -> String {
    let mut bytes = Vec::new();
    app.program_status.flush(&mut bytes);
    String::from_utf8(bytes).expect("ASCII records")
}

fn record(state: &str) -> String {
    format!("\x1b]7501;state={state}:app=otto\x1b\\")
}

fn system_lines(app: &App) -> Vec<String> {
    app.entries
        .iter()
        .filter(|entry| entry.kind == Some(EntryKind::System))
        .map(|entry| entry.raw.clone())
        .collect()
}

fn keys_with(events: Vec<TuiEvent>) -> (mpsc::Sender<TuiEvent>, mpsc::Receiver<TuiEvent>) {
    let (send, keys) = mpsc::channel(8);
    for event in events {
        send.try_send(event).expect("queue key");
    }
    (send, keys)
}

/// Sends Esc once the provider waits for cancellation.
async fn esc_when_waiting(provider: &Scripted, send: &mpsc::Sender<TuiEvent>) {
    provider.waiting.notified().await;
    send.send(TuiEvent::Key(KeyCode::Esc.into()))
        .await
        .expect("send Esc");
}

fn push_notification(tasks: &otto_subagent::tasks::Tasks) {
    tasks.notifications().push(otto_core::inbox::Notification {
        task_id: "t1".to_string(),
        text: "[task-notification] task t1 succeeded".to_string(),
        ..Default::default()
    });
}

/// Two answered turns: compaction keeps the latest user turn and summarizes
/// the earlier one.
async fn seed_two_turns(
    app: &mut App,
    terminal: &mut Terminal<TestBackend>,
    keys: &mut mpsc::Receiver<TuiEvent>,
    controller: &Controller,
    cancel: &CancellationToken,
) {
    for question in ["first question", "second question"] {
        run_turn(
            app,
            terminal,
            keys,
            controller,
            cancel,
            question.into(),
            None,
            Vec::new(),
        )
        .await
        .expect("seed turn");
    }
}

#[tokio::test]
async fn a_wake_that_races_a_prompt_or_a_close_is_skipped_without_an_error() {
    let provider = Scripted::new(vec![Step::Reply("unused".into())]);
    let fixture = scripted_controller(&provider);
    let controller = &fixture.controller;
    let mut app = App::new(&app::Backend::Local(controller));
    let mut terminal = terminal();
    let (_send, mut keys) = keys_with(Vec::new());
    let cancel = CancellationToken::new();

    let held = controller.begin_operation().expect("hold prompt admission");
    let result = run_wake(&mut app, &mut terminal, &mut keys, controller, &cancel).await;
    assert!(matches!(result, Ok(())), "{result:?}");
    drop(held);

    controller.close().expect("close");
    let result = run_wake(&mut app, &mut terminal, &mut keys, controller, &cancel).await;
    assert!(matches!(result, Ok(())), "{result:?}");
    assert!(!app.busy());
    assert_eq!(provider.calls(), 0);
}

/// Esc stops the wake turn: the terminal status is canceled, not failed, and
/// the cancellation is shown once in the transcript.
#[tokio::test]
async fn an_esc_during_a_wake_reports_a_canceled_turn_once() {
    let provider = Scripted::new(vec![Step::WaitForCancel]);
    let fixture = scripted_controller(&provider);
    let controller = &fixture.controller;
    push_notification(&fixture.tasks);
    let mut app = App::new(&app::Backend::Local(controller));
    let mut terminal = terminal();
    let (send, mut keys) = keys_with(Vec::new());
    let cancel = CancellationToken::new();

    let (result, ()) = tokio::time::timeout(Duration::from_secs(5), async {
        tokio::join!(
            run_wake(&mut app, &mut terminal, &mut keys, controller, &cancel),
            esc_when_waiting(&provider, &send)
        )
    })
    .await
    .expect("the wake ends after Esc");

    let message = match result {
        Err(ReplError::Turn {
            fatal: false,
            message,
        }) => message,
        other => panic!("a non-fatal turn error expected, got {other:?}"),
    };
    assert_eq!(status_records(&mut app), record("idle"));
    let shown = system_lines(&app)
        .iter()
        .filter(|line| **line == message)
        .count();
    assert_eq!(shown, 1, "{:?}", system_lines(&app));
    assert!(!app.busy());
}

#[tokio::test]
async fn compacting_an_empty_session_shows_one_no_op_line_in_the_last_frame() {
    let workspace = tempfile::tempdir().expect("workspace");
    let sessions = tempfile::tempdir().expect("sessions");
    let controller = otto_controller::fixtures::controller(workspace.path(), sessions.path()).await;
    let mut app = App::new(&app::Backend::Local(&controller));
    let mut terminal = terminal();
    let (_send, mut keys) = keys_with(Vec::new());
    let cancel = CancellationToken::new();

    let result = run_compact(
        &mut app,
        &mut terminal,
        &mut keys,
        &controller,
        &cancel,
        String::new(),
    )
    .await;
    assert!(matches!(result, Ok(())), "{result:?}");
    assert_eq!(system_lines(&app), ["[context] no-op"]);
    assert_eq!(
        screen(&terminal).matches("[context] no-op").count(),
        1,
        "the frame drawn when the compaction ends shows the line"
    );
    assert_eq!(status_records(&mut app), record("done"));
}

#[tokio::test]
async fn compacting_a_turn_shows_one_compaction_line() {
    let summary = [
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
    .map(|heading| format!("{heading}\nnone\n"))
    .collect::<Vec<_>>()
    .join("\n");
    let provider = Scripted::new(vec![
        Step::Reply("first answer".into()),
        Step::Reply("second answer".into()),
        Step::Reply(summary),
    ]);
    let fixture = scripted_controller(&provider);
    let controller = &fixture.controller;
    let mut app = App::new(&app::Backend::Local(controller));
    let mut terminal = terminal();
    let (_send, mut keys) = keys_with(Vec::new());
    let cancel = CancellationToken::new();
    seed_two_turns(&mut app, &mut terminal, &mut keys, controller, &cancel).await;
    let before = system_lines(&app).len();

    let result = run_compact(
        &mut app,
        &mut terminal,
        &mut keys,
        controller,
        &cancel,
        String::new(),
    )
    .await;
    assert!(matches!(result, Ok(())), "{result:?}");
    assert_eq!(provider.calls(), 3, "the compaction asked for a summary");
    let added = system_lines(&app)[before..].to_vec();
    assert_eq!(added.len(), 1, "{added:?}");
    assert!(added[0].starts_with("[context] compacted "), "{added:?}");
}

#[tokio::test]
async fn a_compaction_refused_while_a_prompt_runs_is_reported_as_busy() {
    let workspace = tempfile::tempdir().expect("workspace");
    let sessions = tempfile::tempdir().expect("sessions");
    let controller = otto_controller::fixtures::controller(workspace.path(), sessions.path()).await;
    let mut app = App::new(&app::Backend::Local(&controller));
    let entries = app.entries.len();
    let mut terminal = terminal();
    let (_send, mut keys) = keys_with(Vec::new());
    let cancel = CancellationToken::new();
    let _held = controller.begin_operation().expect("hold prompt admission");

    let result = run_compact(
        &mut app,
        &mut terminal,
        &mut keys,
        &controller,
        &cancel,
        String::new(),
    )
    .await;
    assert!(
        matches!(&result, Err(ReplError::Turn { fatal: false, message }) if message == otto_controller::PROMPT_ACTIVE),
        "{result:?}"
    );
    assert_eq!(
        app.composer_notice_lines(),
        [otto_controller::PROMPT_ACTIVE]
    );
    assert_eq!(app.entries.len(), entries);
    assert_eq!(status_records(&mut app), record("error"));
}

/// Esc stops the summary request: `/compact` returns without an error and the
/// status is canceled. The only transcript line is the agent's own error event.
#[tokio::test]
async fn an_esc_during_a_compaction_ends_it_as_canceled_without_a_turn_error() {
    let provider = Scripted::new(vec![
        Step::Reply("first answer".into()),
        Step::Reply("second answer".into()),
        Step::WaitForCancel,
    ]);
    let fixture = scripted_controller(&provider);
    let controller = &fixture.controller;
    let mut app = App::new(&app::Backend::Local(controller));
    let mut terminal = terminal();
    let (send, mut keys) = keys_with(Vec::new());
    let cancel = CancellationToken::new();
    seed_two_turns(&mut app, &mut terminal, &mut keys, controller, &cancel).await;
    let before = app.entries.len();
    status_records(&mut app);

    let (result, ()) = tokio::time::timeout(Duration::from_secs(5), async {
        tokio::join!(
            run_compact(
                &mut app,
                &mut terminal,
                &mut keys,
                controller,
                &cancel,
                String::new(),
            ),
            esc_when_waiting(&provider, &send)
        )
    })
    .await
    .expect("the compaction ends after Esc");
    assert!(matches!(result, Ok(())), "{result:?}");
    assert_eq!(
        provider.calls(),
        3,
        "Esc arrived during the summary request"
    );
    assert_eq!(status_records(&mut app), record("idle"));
    let added: Vec<_> = app.entries[before..]
        .iter()
        .filter(|entry| entry.kind == Some(EntryKind::System))
        .map(|entry| entry.raw.clone())
        .collect();
    assert_eq!(added, ["provider call was cancelled"]);
}

#[test]
fn progress_writer_sends_each_write_as_one_frontend_notice() {
    use std::io::Write as _;
    let (tx, mut events) = mpsc::unbounded_channel();
    let mut writer = ProgressWriter { tx };
    assert_eq!(writer.write(b"step one").expect("write"), 8);
    writer.flush().expect("flush");
    let event = events.try_recv().expect("one event");
    assert_eq!(event.event_type, "frontend_notice");
    assert_eq!(event.text, "step one");
    assert!(events.try_recv().is_err());
}

#[tokio::test]
async fn progress_notices_append_to_one_system_entry_and_other_events_are_ignored() {
    let workspace = tempfile::tempdir().expect("workspace");
    let sessions = tempfile::tempdir().expect("sessions");
    let controller = otto_controller::fixtures::controller(workspace.path(), sessions.path()).await;
    let mut app = App::new(&app::Backend::Local(&controller));
    app.push_system("earlier line");
    let notice = |text: &str| WireEvent {
        event_type: "frontend_notice".into(),
        text: text.into(),
        ..Default::default()
    };
    append_progress(
        &mut app,
        "login-output-1",
        &WireEvent {
            event_type: "text_delta".into(),
            text: "ignored".into(),
            ..Default::default()
        },
    );
    assert_eq!(app.entries.len(), 1);
    append_progress(&mut app, "login-output-1", &notice("Open "));
    append_progress(&mut app, "login-output-1", &notice("the link\n"));
    assert_eq!(app.entries.len(), 2);
    assert_eq!(app.entries[0].raw, "earlier line");
    let entry = &app.entries[1];
    assert_eq!(entry.id, "login-output-1");
    assert_eq!(entry.kind, Some(EntryKind::System));
    assert_eq!(entry.raw, "Open the link\n");
}

#[tokio::test]
async fn login_and_mcp_login_show_their_output_as_one_progress_entry() {
    let workspace = tempfile::tempdir().expect("workspace");
    let sessions = tempfile::tempdir().expect("sessions");
    let controller = otto_controller::fixtures::controller(workspace.path(), sessions.path()).await;
    let mut app = App::new(&app::Backend::Local(&controller));
    let mut terminal = terminal();
    let (_send, mut keys) = keys_with(Vec::new());
    let cancel = CancellationToken::new();

    login_dispatch(
        &mut app,
        &mut terminal,
        &mut keys,
        &controller,
        "bogus",
        &cancel,
    )
    .await;
    mcp_login_dispatch(
        &mut app,
        &mut terminal,
        &mut keys,
        &controller,
        "nosuch",
        &cancel,
    )
    .await;
    let rows: Vec<(String, Option<EntryKind>, String)> = app
        .entries
        .iter()
        .map(|entry| (entry.id.clone(), entry.kind, entry.raw.clone()))
        .collect();
    // The fixture configures no credentials file, so `/login` cannot sign in.
    assert!(controller.auth_path().is_empty());
    let login_output = format!("{}\n", otto_auth::AuthError::InteractiveUnavailable);
    assert_eq!(
        rows,
        [
            (
                "login-output-0".to_string(),
                Some(EntryKind::System),
                login_output
            ),
            (
                "mcp-login-output-1".to_string(),
                Some(EntryKind::System),
                "unknown MCP server: nosuch\n".to_string()
            ),
        ]
    );
    assert!(!app.busy());
}
