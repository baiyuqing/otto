//! Turn error propagation, local event frames, recall delivery, the wake turn
//! before restored prompts, the accepted-input label and the OSC 7501 state
//! after a turn canceled from the keyboard.
use super::*;
use std::sync::Mutex;
use std::time::Duration;

use crossterm::event::KeyCode;
use otto_agent::memory::live::RecallOutcome;
use otto_assembly::builder::Runner;
use otto_core::model::{
    Block, BlockType, EffectCertainty, FinishReason, InputDelivery, Message, Role,
};
use otto_core::operation::OperationControl;
use otto_core::provider::{
    Provider, ProviderError, ProviderSettlement, Request as ProviderRequest,
    Response as ProviderResponse, StreamEvent, StreamSink,
};
use otto_subagent::tasks::Tasks;
use ratatui::backend::TestBackend;

const BOUND: Duration = Duration::from_secs(10);

/// Records the role of each request's last message. A blocking provider waits
/// for the operation's cancellation and then reports a cancelled call.
struct RecordingProvider {
    roles: Mutex<Vec<Role>>,
    calls: tokio::sync::watch::Sender<usize>,
    block_until_cancelled: bool,
}

impl RecordingProvider {
    fn new(block_until_cancelled: bool) -> Arc<Self> {
        Arc::new(Self {
            roles: Mutex::new(Vec::new()),
            calls: tokio::sync::watch::channel(0).0,
            block_until_cancelled,
        })
    }

    fn roles(&self) -> Vec<Role> {
        self.roles.lock().expect("roles").clone()
    }

    async fn wait_calls(&self, count: usize) {
        let mut receiver = self.calls.subscribe();
        receiver
            .wait_for(|seen| *seen >= count)
            .await
            .expect("sender");
    }
}

#[async_trait::async_trait]
impl Provider for RecordingProvider {
    async fn complete(
        &self,
        request: &ProviderRequest,
        emit: StreamSink<'_>,
        control: &dyn OperationControl,
    ) -> ProviderSettlement {
        let call = {
            let mut roles = self.roles.lock().expect("roles");
            roles.push(
                request
                    .messages
                    .last()
                    .map(|message| message.role.clone())
                    .unwrap_or(Role::User),
            );
            roles.len()
        };
        self.calls.send_modify(|seen| *seen = call);
        if self.block_until_cancelled {
            control.cancellation_token().cancelled().await;
            return ProviderSettlement::failed(
                ProviderError::Cancelled,
                0,
                EffectCertainty::NotStarted,
            );
        }
        let text = format!("answer {call}");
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
            0,
        )
    }
}

/// A controller whose runner calls `provider`, with an in-memory turn queue.
fn controller(
    workspace: &std::path::Path,
    sessions: &std::path::Path,
    provider: &Arc<RecordingProvider>,
    tasks: &Arc<Tasks>,
) -> Arc<Controller> {
    let builder = otto_assembly::fixtures::builder(workspace, sessions);
    let runtime = otto_assembly::fixtures::initial_runtime(&builder);
    let session = builder.create_session(&runtime).expect("session");
    let info = builder.runtime_info(&runtime);
    let runner = Runner::scripted(
        session.clone(),
        Arc::clone(provider) as Arc<dyn Provider + Send + Sync>,
        Arc::clone(tasks),
    );
    runner
        .task_control()
        .set_turn_queue_journal(Arc::new(otto_core::mailbox::InMemoryMailbox::default()));
    Arc::new(Controller::new(builder, true, session, runner, info))
}

fn program_status(app: &mut App) -> String {
    let mut bytes = Vec::new();
    app.program_status.flush(&mut bytes);
    String::from_utf8(bytes).expect("utf-8")
}

fn lookup(message_id: &str, outcome: RecallOutcome) -> LiveRecall {
    LiveRecall {
        message_id: message_id.into(),
        outcome,
        records: Vec::new(),
        finished: false,
    }
}

#[test]
fn only_a_non_fatal_turn_failure_is_swallowed() {
    assert!(
        propagate_turn_error(ReplError::Turn {
            message: "provider failed".into(),
            fatal: false,
        })
        .is_ok()
    );
    assert!(matches!(
        propagate_turn_error(ReplError::Turn {
            message: "disk full".into(),
            fatal: true,
        }),
        Err(ReplError::Turn { message, fatal: true }) if message == "disk full"
    ));
    assert!(matches!(
        propagate_turn_error(ReplError::Cancelled),
        Err(ReplError::Cancelled)
    ));
}

#[test]
fn a_local_event_becomes_its_wire_frame() {
    let mut last_llm = None;
    let frame = local_frame(
        &Event::TextDelta {
            text: "partial reply".into(),
        },
        &mut last_llm,
    );
    assert_eq!(frame.event_type, "text_delta");
    assert_eq!(frame.text, "partial reply");
    assert_eq!(
        last_llm, None,
        "only an ordinary provider call has a timing"
    );
}

#[tokio::test]
async fn receive_recall_returns_the_next_lookup_until_the_channel_closes() {
    let (sender, receiver) = mpsc::unbounded_channel();
    sender
        .send(lookup("m1", RecallOutcome::Returned(0)))
        .expect("send");
    let mut receiver = Some(receiver);
    let received = tokio::time::timeout(BOUND, receive_recall(&mut receiver))
        .await
        .expect("bounded wait")
        .expect("a queued lookup");
    assert_eq!(received.message_id, "m1");
    assert_eq!(received.outcome, RecallOutcome::Returned(0));
    drop(sender);
    let closed = tokio::time::timeout(BOUND, receive_recall(&mut receiver))
        .await
        .expect("bounded wait");
    assert!(closed.is_none());
}

/// Lookups already queued when the turn ends or an event arrives are added to
/// the transcript, in order, before anything else is applied.
#[test]
fn ready_lookups_are_added_to_the_transcript_in_order() {
    let remote = crate::tui::attach::Remote::offline(Vec::new());
    let mut app = App::new(&app::Backend::Attach(&remote));
    let mut terminal = Terminal::new(TestBackend::new(60, 16)).expect("terminal");
    let (sender, receiver) = mpsc::unbounded_channel();
    sender
        .send(lookup("m1", RecallOutcome::NotRun))
        .expect("send");
    sender
        .send(lookup("m2", RecallOutcome::Failed))
        .expect("send");
    let mut receiver = Some(receiver);
    apply_ready_recall(&mut app, &mut terminal, &mut receiver);
    let recalls: Vec<_> = app
        .entries
        .iter()
        .filter_map(|entry| Some((entry.id.as_str(), entry.recall.as_ref()?.outcome)))
        .collect();
    assert_eq!(
        recalls,
        [
            ("live-recall:m1", RecallOutcome::NotRun),
            ("live-recall:m2", RecallOutcome::Failed),
        ]
    );
}

/// A pending sub-agent notification is answered by a wake turn before the
/// restored prompts run.
#[tokio::test]
async fn a_pending_notification_wakes_the_agent_before_restored_prompts() {
    let workspace = tempfile::tempdir().expect("workspace");
    let sessions = tempfile::tempdir().expect("sessions");
    let provider = RecordingProvider::new(false);
    let tasks = Arc::new(Tasks::new());
    let controller = controller(workspace.path(), sessions.path(), &provider, &tasks);
    controller
        .turn_queue()
        .expect("journal")
        .save(&otto_controller::turn_queue::QueuedPrompt {
            input_provenance: None,
            input_id: "in-1".into(),
            turn_id: String::new(),
            text: "saved prompt".into(),
            channel: None,
            origin: None,
            image_dropped: false,
        })
        .expect("save");
    tasks.notifications().push(otto_core::inbox::Notification {
        task_id: "t1".into(),
        text: "[task-notification] task t1 succeeded".into(),
        ..otto_core::inbox::Notification::default()
    });
    let mut app = App::new(&app::Backend::Local(&controller));
    let mut terminal = Terminal::new(TestBackend::new(80, 24)).expect("terminal");
    let (_keys_tx, mut keys) = mpsc::channel(1);
    let cancel = CancellationToken::new();
    tokio::time::timeout(
        BOUND,
        run_restored_prompts(&mut app, &mut terminal, &mut keys, &controller, &cancel),
    )
    .await
    .expect("bounded run")
    .expect("restored prompts run");
    assert_eq!(provider.roles(), [Role::Context, Role::User]);
}

/// The accepted label of a recorded submission shows that submission's
/// provenance (here queued delivery), not the default local direct one.
#[tokio::test]
async fn an_accepted_input_is_labeled_with_its_recorded_provenance() {
    let workspace = tempfile::tempdir().expect("workspace");
    let sessions = tempfile::tempdir().expect("sessions");
    let controller = otto_controller::fixtures::controller(workspace.path(), sessions.path()).await;
    let record = controller
        .prepare_input("queued words", InputDelivery::Queued)
        .expect("record");
    let mut app = App::new(&app::Backend::Local(&controller));
    let _active = controller.begin_operation().expect("hold prompt admission");
    let mut terminal = Terminal::new(TestBackend::new(80, 24)).expect("terminal");
    let (_keys_tx, mut keys) = mpsc::channel(1);
    let cancel = CancellationToken::new();
    let result = run_turn(
        &mut app,
        &mut terminal,
        &mut keys,
        &controller,
        &cancel,
        "queued words".into(),
        Some(&record.id),
        Vec::new(),
    )
    .await;
    assert!(matches!(result, Err(ReplError::Turn { fatal: false, .. })));
    let entry_id = format!("input-{}", record.id);
    let entry = app
        .entries
        .iter()
        .find(|entry| entry.id == entry_id)
        .expect("accepted input entry");
    assert_eq!(
        entry.input_label,
        format!(
            "[{}] {{\"source\":\"tui\",\"transport\":\"local\",\"delivery\":\"queued\"}} / accepted (not yet delivery evidence)",
            record.id
        )
    );
}

/// Esc cancels only the turn, not the session; the terminal status is idle,
/// not error.
#[tokio::test]
async fn a_turn_canceled_from_the_keyboard_reports_idle_not_error() {
    let workspace = tempfile::tempdir().expect("workspace");
    let sessions = tempfile::tempdir().expect("sessions");
    let provider = RecordingProvider::new(true);
    let tasks = Arc::new(Tasks::new());
    let controller = controller(workspace.path(), sessions.path(), &provider, &tasks);
    let mut app = App::new(&app::Backend::Local(&controller));
    program_status(&mut app);
    let mut terminal = Terminal::new(TestBackend::new(80, 24)).expect("terminal");
    let (keys_tx, mut keys) = mpsc::channel(1);
    let cancel = CancellationToken::new();
    let press_esc = async {
        provider.wait_calls(1).await;
        keys_tx
            .send(TuiEvent::Key(KeyCode::Esc.into()))
            .await
            .expect("send Esc");
    };
    let (result, ()) = tokio::time::timeout(BOUND, async {
        tokio::join!(
            run_turn(
                &mut app,
                &mut terminal,
                &mut keys,
                &controller,
                &cancel,
                "wait".into(),
                None,
                Vec::new(),
            ),
            press_esc
        )
    })
    .await
    .expect("bounded turn");
    assert!(!cancel.is_cancelled());
    assert!(
        matches!(result, Err(ReplError::Turn { fatal: false, .. })),
        "{result:?}"
    );
    // Each redraw flushes the queued records (discarded here: no terminal sink),
    // so only the record queued by the turn's completion is left.
    assert_eq!(
        program_status(&mut app),
        "\x1b]7501;state=idle:app=otto\x1b\\"
    );
}
