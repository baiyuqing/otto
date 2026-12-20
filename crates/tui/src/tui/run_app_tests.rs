//! The idle loop of `run_app`: a prompt from a command, a wake after a turn,
//! a prompt queued behind a pending write, and draining writes on exit.

use std::time::Duration;

use crossterm::event::KeyCode;
use otto_core::inbox::Notification;
use otto_core::model::{Block, FinishReason, Message, Role};
use otto_core::operation::OperationControl;
use otto_core::provider::{
    Provider, ProviderSettlement, Request as ProviderRequest, Response as ProviderResponse,
    StreamSink,
};
use ratatui::backend::TestBackend;
use tokio::sync::{Notify, watch};

use super::*;

/// The bound on every wait for the loop.
const WAIT: Duration = Duration::from_secs(5);

/// Records the role and text of the last request message of every call and
/// answers `done`. With `hold_first`, the first call waits for `release`.
struct Recorded {
    calls: watch::Sender<Vec<(Role, String)>>,
    hold_first: bool,
    started: Notify,
    release: Notify,
}

impl Recorded {
    fn new(hold_first: bool) -> Arc<Self> {
        Arc::new(Self {
            calls: watch::channel(Vec::new()).0,
            hold_first,
            started: Notify::new(),
            release: Notify::new(),
        })
    }

    fn calls(&self) -> Vec<(Role, String)> {
        self.calls.borrow().clone()
    }

    async fn wait_calls(&self, count: usize) {
        let mut receiver = self.calls.subscribe();
        tokio::time::timeout(WAIT, receiver.wait_for(|calls| calls.len() >= count))
            .await
            .unwrap_or_else(|_| panic!("provider call {count} did not happen"))
            .expect("sender");
    }
}

#[async_trait::async_trait]
impl Provider for Recorded {
    async fn complete(
        &self,
        request: &ProviderRequest,
        _: StreamSink<'_>,
        _: &dyn OperationControl,
    ) -> ProviderSettlement {
        let last = request
            .messages
            .last()
            .map(|message| (message.role.clone(), message.text()))
            .expect("a request message");
        let mut call = 0;
        self.calls.send_modify(|calls| {
            calls.push(last);
            call = calls.len();
        });
        if self.hold_first && call == 1 {
            self.started.notify_one();
            self.release.notified().await;
        }
        ProviderSettlement::succeeded(
            ProviderResponse {
                message: Message {
                    role: Role::Assistant,
                    blocks: vec![Block::text("done")],
                    finish_reason: Some(FinishReason::Stop),
                    ..Message::default()
                },
                ..ProviderResponse::default()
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

fn fixture(provider: &Arc<Recorded>) -> Fixture {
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

/// A key channel that already holds `lines`, each pasted and submitted.
fn submitted(lines: &[&str]) -> (mpsc::Sender<TuiEvent>, mpsc::Receiver<TuiEvent>) {
    let (send, keys) = mpsc::channel(2 * lines.len() + 1);
    for line in lines {
        send.try_send(TuiEvent::Paste((*line).into()))
            .expect("paste");
        send.try_send(TuiEvent::Key(KeyCode::Enter.into()))
            .expect("enter");
    }
    (send, keys)
}

fn terminal() -> Terminal<TestBackend> {
    Terminal::new(TestBackend::new(100, 30)).expect("terminal")
}

/// The last frame the loop drew, one line per row.
fn screen(terminal: &Terminal<TestBackend>) -> String {
    let buffer = terminal.backend().buffer();
    (0..buffer.area.height)
        .map(|y| {
            (0..buffer.area.width)
                .filter_map(|x| buffer.cell((x, y)))
                .map(|cell| cell.symbol())
                .collect::<String>()
                .trim_end()
                .to_owned()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// `/init` runs its prompt as a turn. A task notification that arrives while
/// that turn waits for the model is not part of the turn, so the loop starts
/// a wake turn for it once the turn ends.
#[tokio::test]
async fn a_notification_during_a_command_prompt_starts_a_wake_after_it() {
    let provider = Recorded::new(true);
    let fixture = fixture(&provider);
    let (_send, mut keys) = submitted(&["/init"]);
    let mut terminal = terminal();
    let cancel = CancellationToken::new();
    let driver = async {
        tokio::time::timeout(WAIT, provider.started.notified())
            .await
            .expect("the /init turn calls the provider");
        fixture.tasks.notifications().push(Notification {
            task_id: "t1".into(),
            text: "[task-notification] task t1 succeeded".into(),
            ..Notification::default()
        });
        provider.release.notify_one();
        provider.wait_calls(2).await;
        cancel.cancel();
    };
    let (result, ()) = tokio::join!(
        run_app(
            &mut terminal,
            &fixture.controller,
            &cancel,
            &mut keys,
            Default::default(),
            Default::default(),
        ),
        driver
    );
    assert!(matches!(result, Err(ReplError::Cancelled)), "{result:?}");
    let calls = provider.calls();
    assert_eq!(
        calls[0],
        (Role::User, otto_agent::INIT_PROMPT.to_string()),
        "the /init prompt"
    );
    assert_eq!(
        calls[1].0,
        Role::Context,
        "the wake delivers the notification"
    );
    assert_eq!(calls.len(), 2);
}

/// Text submitted while `/rename` is still being written is queued; it runs
/// as a turn once the write completes, without another key press.
#[tokio::test]
async fn a_prompt_queued_behind_a_pending_write_runs_when_the_write_completes() {
    let provider = Recorded::new(false);
    let fixture = fixture(&provider);
    let (send, mut keys) = submitted(&["/rename release", "hello"]);
    let mut terminal = terminal();
    let cancel = CancellationToken::new();
    let driver = async {
        provider.wait_calls(1).await;
        // The loop ends at its next idle wait, after the turn has finished.
        drop(send);
    };
    let (result, ()) = tokio::join!(
        run_app(
            &mut terminal,
            &fixture.controller,
            &cancel,
            &mut keys,
            Default::default(),
            Default::default(),
        ),
        driver
    );
    assert!(result.is_ok(), "{result:?}");
    assert_eq!(provider.calls(), [(Role::User, "hello".to_string())]);
    assert_eq!(fixture.controller.info().session_name, "release");
    let delivered: Vec<_> = fixture
        .controller
        .input_submissions()
        .expect("submissions")
        .into_iter()
        .map(|record| (record.text, record.state))
        .collect();
    assert_eq!(delivered, [("hello".to_string(), "delivered".to_string())]);
    let id = &fixture.controller.input_submissions().expect("submissions")[0].id;
    let screen = screen(&terminal);
    let label = format!(
        "\u{276f} hello\n   [{id}] {{\"source\":\"tui\",\"transport\":\"local\",\"delivery\":\"queued\"}} /\n   delivered"
    );
    assert!(screen.contains(&label), "{screen}");
    assert!(
        screen.contains(&format!("[{id}] delivered; /inputs for recovery status")),
        "{screen}"
    );
    assert!(!screen.contains("not yet delivery evidence"), "{screen}");
}

/// Closing the key channel ends the loop only after the pending `/rename`
/// write has completed.
#[tokio::test]
async fn closing_the_input_waits_for_a_pending_write() {
    let provider = Recorded::new(false);
    let fixture = fixture(&provider);
    let (send, mut keys) = submitted(&["/rename release"]);
    drop(send);
    let mut terminal = terminal();
    let result = tokio::time::timeout(
        WAIT,
        run_app(
            &mut terminal,
            &fixture.controller,
            &CancellationToken::new(),
            &mut keys,
            Default::default(),
            Default::default(),
        ),
    )
    .await
    .expect("the loop ends when the input closes");
    assert!(result.is_ok(), "{result:?}");
    // Read before this test yields again, so a write left running cannot
    // finish in between.
    assert_eq!(fixture.controller.info().session_name, "release");
    assert!(provider.calls().is_empty());
}
