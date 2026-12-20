//! The test host and the controller fixture of the scheduler tests.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use otto_assembly::builder::Runner;
use otto_assembly::fixtures::{builder, initial_runtime};
use otto_core::mailbox::{InMemoryMailbox, PersistError};
use otto_core::model::{InputProvenance, Usage};
use otto_subagent::doubles::{FakeProvider, assistant_text, match_any};
use otto_subagent::tasks::Tasks;
use otto_turn_limits::budget::{BudgetPolicy, Limit};
use tokio::sync::{Notify, mpsc};
use tokio_util::sync::CancellationToken;

use crate::turn_queue::{QueuedPrompt, TurnQueue};
use crate::turn_scheduler::{
    BoxFuture, Discard, QueueRequest, Queued, RunResult, TurnHost, TurnScheduler,
};
use crate::{ApprovalDecision, Controller, Step, WakeOperation};

/// What the host saw, in call order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Event {
    Queued(String),
    Wake,
    Discarded(String, Discard),
    WakeFailed(String),
}

/// The journal's persistence mode.
pub(super) const PERSIST_OK: u8 = 0;
pub(super) const PERSIST_FAILS: u8 = 1;
pub(super) const PERSIST_UNKNOWN: u8 = 2;

/// A host whose handles are the item keys. Queued runs and wake runs end when
/// the test calls [`TestHost::release`], when they are cancelled, or at once
/// when the corresponding hold flag is off.
pub(super) struct TestHost {
    controller: Arc<Controller>,
    events: mpsc::UnboundedSender<Event>,
    pub hold_queued: AtomicBool,
    pub hold_wake: AtomicBool,
    /// Whether a wake run consumes the pending notifications.
    pub drain_on_wake: AtomicBool,
    release: Notify,
    wake_results: Mutex<VecDeque<RunResult>>,
    pub changed: AtomicUsize,
    pub provenance: Mutex<Vec<(String, Option<InputProvenance>)>>,
    /// The texts of the pending notifications when each queued run started.
    pub notifications_at_start: Mutex<Vec<(String, Vec<String>)>>,
    /// The key and the turn id of each queued run, in start order.
    pub turn_ids: Mutex<Vec<(String, Option<String>)>>,
}

impl TestHost {
    pub fn new(controller: &Arc<Controller>) -> (Arc<Self>, Events) {
        let (events, receiver) = mpsc::unbounded_channel();
        let host = Arc::new(Self {
            controller: Arc::clone(controller),
            events,
            hold_queued: AtomicBool::new(false),
            hold_wake: AtomicBool::new(false),
            drain_on_wake: AtomicBool::new(true),
            release: Notify::new(),
            wake_results: Mutex::new(VecDeque::new()),
            changed: AtomicUsize::new(0),
            provenance: Mutex::new(Vec::new()),
            notifications_at_start: Mutex::new(Vec::new()),
            turn_ids: Mutex::new(Vec::new()),
        });
        (host, Events(receiver))
    }

    /// Ends the run that waits.
    pub fn release(&self) {
        self.release.notify_one();
    }

    /// The results of the next wake runs, in order. After they are used up a
    /// wake run completes.
    pub fn script_wakes(&self, results: impl IntoIterator<Item = RunResult>) {
        self.wake_results.lock().unwrap().extend(results);
    }

    fn consume_notifications(&self) {
        if let Some(mailbox) = self.controller.notification_mailbox() {
            let _ = mailbox.drain();
        }
    }

    async fn wait(&self, cancel: &CancellationToken) -> RunResult {
        tokio::select! {
            () = self.release.notified() => RunResult::Completed,
            () = cancel.cancelled() => RunResult::Cancelled,
        }
    }
}

impl TurnHost for TestHost {
    type Handle = String;

    fn restored(&self, prompt: &QueuedPrompt) -> String {
        format!("restored:{}", prompt.input_id)
    }

    fn run_queued(
        &self,
        item: Queued<String>,
        cancel: CancellationToken,
    ) -> BoxFuture<'_, RunResult> {
        Box::pin(async move {
            self.provenance
                .lock()
                .unwrap()
                .push((item.key.clone(), item.input_provenance));
            self.turn_ids
                .lock()
                .unwrap()
                .push((item.key.clone(), item.turn_id.clone()));
            let pending = self
                .controller
                .notification_mailbox()
                .map(|mailbox| mailbox.snapshot())
                .unwrap_or_default()
                .into_iter()
                .map(|notification| notification.text)
                .collect();
            self.notifications_at_start
                .lock()
                .unwrap()
                .push((item.key.clone(), pending));
            let _ = self.events.send(Event::Queued(item.key));
            // The user message delivers the pending notifications.
            self.consume_notifications();
            if self.hold_queued.load(Ordering::SeqCst) {
                return self.wait(&cancel).await;
            }
            RunResult::Completed
        })
    }

    fn run_wake<'a>(
        &'a self,
        wake: WakeOperation<'a>,
        cancel: CancellationToken,
    ) -> BoxFuture<'a, RunResult> {
        Box::pin(async move {
            let _ = self.events.send(Event::Wake);
            drop(wake);
            let scripted = self.wake_results.lock().unwrap().pop_front();
            if self.hold_wake.load(Ordering::SeqCst) {
                let result = self.wait(&cancel).await;
                if self.drain_on_wake.load(Ordering::SeqCst) {
                    self.consume_notifications();
                }
                return scripted.unwrap_or(result);
            }
            if self.drain_on_wake.load(Ordering::SeqCst) {
                self.consume_notifications();
            }
            scripted.unwrap_or(RunResult::Completed)
        })
    }

    fn discarded(&self, handle: String, reason: Discard) {
        let _ = self.events.send(Event::Discarded(handle, reason));
    }

    fn changed(&self) {
        self.changed.fetch_add(1, Ordering::SeqCst);
    }

    fn wake_failed(&self, error: &str) {
        let _ = self.events.send(Event::WakeFailed(error.to_string()));
    }
}

/// The receiving end of the host's events.
pub(super) struct Events(mpsc::UnboundedReceiver<Event>);

impl Events {
    /// The next event. The limit only turns a hang into a failure. Tests with a
    /// paused clock reach their timers first.
    pub async fn next(&mut self) -> Event {
        tokio::time::timeout(Duration::from_secs(1000), self.0.recv())
            .await
            .expect("an event within the limit")
            .expect("the host is alive")
    }

    /// Whether an event is already waiting.
    pub fn try_next(&mut self) -> Option<Event> {
        self.0.try_recv().ok()
    }

    /// Waits for `limit` of the clock and reports whether an event arrived.
    pub async fn arrives_within(&mut self, limit: Duration) -> Option<Event> {
        tokio::time::timeout(limit, self.0.recv())
            .await
            .ok()
            .flatten()
    }
}

/// A controller on temporary directories whose turn queue journal the test
/// owns.
pub(super) struct World {
    pub controller: Arc<Controller>,
    pub tasks: Arc<Tasks>,
    pub journal: Arc<InMemoryMailbox>,
    pub persist: Arc<AtomicU8>,
    _dirs: [tempfile::TempDir; 2],
}

#[derive(Default)]
pub(super) struct WorldOptions {
    /// Prompts already in the journal, as after a restart.
    pub saved: Vec<QueuedPrompt>,
    /// The session's root turn used up its token budget.
    pub exhausted: bool,
}

pub(super) async fn world() -> World {
    world_with(WorldOptions::default()).await
}

pub(super) async fn world_with(options: WorldOptions) -> World {
    let workspace = tempfile::tempdir().expect("workspace");
    let sessions = tempfile::tempdir().expect("sessions");
    let builder = builder(workspace.path(), sessions.path());
    let runtime = initial_runtime(&builder);
    let session = builder.create_session(&runtime).expect("session");
    let provider = FakeProvider::new();
    let tasks = Arc::new(Tasks::new());
    let runner = if options.exhausted {
        provider.add_route(
            match_any,
            vec![assistant_text(
                "answer",
                Usage {
                    input_tokens: 150,
                    ..Usage::default()
                },
            )],
        );
        Runner::scripted_with_budget(
            session.clone(),
            provider,
            Arc::clone(&tasks),
            Vec::new(),
            BudgetPolicy {
                max_tokens: Limit::from_count(100),
                max_steps: Limit::Unlimited,
                max_duration: Limit::Unlimited,
            },
            None,
        )
    } else {
        Runner::scripted(session.clone(), provider, Arc::clone(&tasks))
    };
    let persist = Arc::new(AtomicU8::new(PERSIST_OK));
    let journal = Arc::new(InMemoryMailbox::new(None));
    let mode = Arc::clone(&persist);
    journal.set_persist(Box::new(move |_| match mode.load(Ordering::SeqCst) {
        PERSIST_OK => Ok(()),
        PERSIST_FAILS => Err(PersistError::before("disk full")),
        _ => Err(PersistError::unknown("directory sync")),
    }));
    let queue = TurnQueue::new(journal.clone());
    for prompt in &options.saved {
        queue.save(prompt).expect("saved before the restart");
    }
    runner
        .task_control()
        .set_turn_queue_journal(journal.clone());
    let info = builder.runtime_info(&runtime);
    let controller = Arc::new(Controller::new(builder, true, session, runner, info));
    if options.exhausted {
        controller
            .run_with_approvals(
                Step::Text("hello"),
                &mut |_| {},
                &CancellationToken::new(),
                |_| async { ApprovalDecision::Deny },
            )
            .await
            .expect("the root turn ends normally");
    }
    World {
        controller,
        tasks,
        journal,
        persist,
        _dirs: [workspace, sessions],
    }
}

impl World {
    /// Opens a scheduler with a fresh host.
    pub fn open(&self) -> (Arc<TurnScheduler<TestHost>>, Arc<TestHost>, Events) {
        let (host, events) = TestHost::new(&self.controller);
        let scheduler = TurnScheduler::open(
            Arc::clone(&self.controller),
            Arc::clone(&host),
            CancellationToken::new(),
        );
        (scheduler, host, events)
    }

    /// Adds a pending notification, which a wake turn delivers.
    pub fn notify(&self, text: &str) {
        self.tasks
            .notifications()
            .push(otto_core::inbox::Notification {
                text: text.to_string(),
                ..otto_core::inbox::Notification::default()
            });
    }
}

pub(super) fn prompt(input_id: &str) -> QueuedPrompt {
    QueuedPrompt {
        input_id: input_id.to_string(),
        turn_id: format!("turn-{input_id}"),
        text: format!("text of {input_id}"),
        channel: None,
        origin: None,
        image_dropped: false,
        input_provenance: None,
    }
}

/// A request whose key, input id and handle are `key`.
pub(super) fn request(key: &str) -> QueueRequest<String> {
    QueueRequest {
        key: key.to_string(),
        input_id: Some(key.to_string()),
        turn_id: Some(format!("turn-{key}")),
        text: format!("text of {key}"),
        image: None,
        channel: None,
        origin: None,
        input_provenance: None,
        handle: key.to_string(),
    }
}
