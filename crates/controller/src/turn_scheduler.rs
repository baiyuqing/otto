//! The turn scheduler `otto serve` and local ACP share: queued inputs, wake
//! turns and the restore of queued inputs after a restart.
//!
//! One [`TurnScheduler`] belongs to one open session. It owns the admission
//! of queued inputs (limit, duplicate input ids, order), their durable copy in
//! the session's turn queue journal ([`crate::turn_queue`]), the trigger and
//! failure retry of wake turns, and the restore of the journal after a
//! restart. A frontend keeps its own protocol and implements [`TurnHost`].
//!
//! Occupancy: the scheduler's own state covers a whole turn, including the
//! wait for an approval, so at most one of these runs at a time: a turn or
//! compaction a frontend runs under a [`Claim`], a queued input, a wake turn.
//! The `Activity` of the controller still admits single steps and is
//! unchanged.
//!
//! Driver: [`TurnScheduler::open`] starts one task that runs queued inputs and
//! wake turns inline, one at a time, in the order of the driver description in
//! `docs/specs/2026-12-13-turn-scheduler.md`.
//!
//! Locking: one `std::sync::Mutex` guards the state and is never held across
//! an `.await`. No [`TurnHost`] method and no `Controller` method that can
//! wait for the controller lock is called while it is held. The journal calls
//! (`save`, `forget`, `clear`) and `has_input` are the exceptions.

mod driver;
#[cfg(test)]
mod tests;

use std::collections::VecDeque;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard};

use otto_core::mailbox::MailboxError;
use otto_core::model::{Block, InputDelivery, InputProvenance};
use otto_session::origin::Origin;
use tokio::sync::{Notify, watch};
use tokio_util::sync::CancellationToken;

use super::turn_queue::{PROMPT_COMMIT_UNKNOWN, QueuedPrompt};
use super::{Channel, Controller, WakeOperation};

/// Most inputs that may wait, restored inputs included.
pub const MAX_QUEUED: usize = 16;
/// Most finished inputs remembered for duplicate detection.
pub const MAX_REMEMBERED_INPUTS: usize = 256;

/// A boxed, sendable future. `TurnHost` methods return these so the driver
/// task's own future stays small.
pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// How one run ended, as the frontend reports it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RunResult {
    /// The turn ran to its end.
    Completed,
    /// The turn was cancelled. This is not a failure.
    Cancelled,
    /// The turn failed. The text is already redacted.
    Error(String),
}

/// Why an item ended without running.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Discard {
    /// `cancel_item` or `cancel_all` removed it.
    Cancelled,
    /// The scheduler closed.
    Closed,
}

/// The queued input a frontend runs. It is the request the frontend made,
/// with its provenance marked as queued when the input had to wait.
pub type Queued<Handle> = QueueRequest<Handle>;

/// What a frontend provides to the scheduler.
///
/// The scheduler never calls these methods while it holds its own lock, and a
/// method must not take a lock that a frontend holds while it calls the
/// scheduler.
pub trait TurnHost: Send + Sync + 'static {
    /// Frontend data kept with each item: serve's `Arc<Turn>`, ACP's `()`.
    type Handle: Clone + Send + Sync + 'static;

    /// Builds the handle for an input read back from the journal.
    fn restored(&self, prompt: &QueuedPrompt) -> Self::Handle;
    /// Runs one queued input to completion on the scheduler's task.
    fn run_queued(
        &self,
        item: Queued<Self::Handle>,
        cancel: CancellationToken,
    ) -> BoxFuture<'_, RunResult>;
    /// Runs a wake turn admitted by `Controller::prepare_wake`. Dropping the
    /// operation without running it releases its claim.
    fn run_wake<'a>(
        &'a self,
        wake: WakeOperation<'a>,
        cancel: CancellationToken,
    ) -> BoxFuture<'a, RunResult>;
    /// An item ends without running: cancelled or the scheduler closed.
    fn discarded(&self, handle: Self::Handle, reason: Discard);
    /// The scheduler's state changed.
    fn changed(&self);
    /// A wake check or wake turn failed. The text is redacted.
    fn wake_failed(&self, error: &str);
}

/// An input to queue.
pub struct QueueRequest<Handle> {
    /// The journal id. It is the input id the user message carries, so a
    /// restart can tell whether the input already ran.
    pub key: String,
    /// The client's input id, for duplicate detection.
    pub input_id: Option<String>,
    /// The frontend's turn id, saved in the journal.
    pub turn_id: Option<String>,
    pub text: String,
    /// Never saved: the journal records only that an image was dropped.
    pub image: Option<Block>,
    pub channel: Option<Channel>,
    pub origin: Option<Origin>,
    pub input_provenance: Option<InputProvenance>,
    pub handle: Handle,
}

/// What a [`Claim`] is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClaimKind {
    Turn,
    Compaction,
}

/// A turn or compaction a frontend runs itself.
#[derive(Clone)]
pub struct ClaimRequest<Handle> {
    pub kind: ClaimKind,
    /// The identity [`TurnScheduler::cancel_item`] matches.
    pub key: Option<String>,
    /// The client's input id, for duplicate detection.
    pub input_id: Option<String>,
    pub handle: Option<Handle>,
}

/// The result of [`TurnScheduler::enqueue`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Enqueued {
    /// Nothing ran or waited. The input was not written to the journal and
    /// the driver starts it at once.
    Started,
    /// The input waits. `position` is the number of waiting inputs ahead of
    /// it, restored inputs included.
    Waiting { position: usize },
}

/// Why the scheduler refused an input or a claim.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScheduleError<Handle> {
    /// The scheduler is closed.
    Closed,
    /// Something runs, waits or is restored, so a claim cannot start.
    Busy,
    /// Sixteen inputs wait, restored inputs included.
    QueueFull,
    /// The same input id is waiting, running or finished recently.
    Tracked(Handle),
    /// The session transcript already holds this input id.
    Delivered,
    /// The journal save failed, so nothing was queued.
    NotPersisted,
    /// The journal outcome is unknown. The input is queued in memory.
    CommitUnknown(Handle),
    /// `claim_when_idle` was cancelled before the scheduler became idle.
    Cancelled,
}

impl<Handle> std::fmt::Display for ScheduleError<Handle> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Closed => super::CLOSED,
            Self::Busy => super::PROMPT_ACTIVE,
            Self::QueueFull => "the turn queue is full",
            Self::Tracked(_) => "the input id is already tracked",
            Self::Delivered => "the transcript already holds this input id",
            Self::NotPersisted => super::turn_queue::PROMPT_NOT_PERSISTED,
            Self::CommitUnknown(_) => PROMPT_COMMIT_UNKNOWN,
            Self::Cancelled => "the wait was cancelled",
        })
    }
}

impl<Handle: std::fmt::Debug> std::error::Error for ScheduleError<Handle> {}

/// A journal write failed. The text is already redacted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JournalError {
    message: String,
    commit_unknown: bool,
}

impl JournalError {
    /// The redacted error text.
    pub fn message(&self) -> &str {
        &self.message
    }

    /// Whether the outcome of the write is unknown: the change may or may not
    /// be durable. `false` means it definitely did not happen.
    pub fn commit_unknown(&self) -> bool {
        self.commit_unknown
    }
}

impl std::fmt::Display for JournalError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for JournalError {}

/// What runs now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunningKind {
    /// A turn under a [`Claim`].
    Turn,
    /// A compaction under a [`Claim`].
    Compaction,
    /// A queued input the driver runs.
    Queued,
    /// A wake turn the driver runs.
    Wake,
}

/// The item that runs now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunningSnapshot<Handle> {
    pub kind: RunningKind,
    pub key: Option<String>,
    pub handle: Option<Handle>,
}

/// The scheduler's state at one moment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Snapshot<Handle> {
    pub running: Option<RunningSnapshot<Handle>>,
    /// Waiting items in run order.
    pub waiting: Vec<Handle>,
    /// Restored items that wait for the first wake check, in journal order.
    pub held: Vec<Handle>,
    /// The driver is deciding whether to run a wake turn. Nothing runs yet,
    /// and a claim is refused with [`ScheduleError::Busy`] until the check
    /// ends. The check takes no `.await` of its own, so it is short. The
    /// change counter of [`TurnScheduler::changes`] grows when it ends.
    pub checking: bool,
    pub closed: bool,
}

struct Item<Handle> {
    request: QueueRequest<Handle>,
    /// The item has an entry in the journal, so a run removes it.
    saved: bool,
    /// The journal record of a restored item, for the restore notice.
    restored: Option<QueuedPrompt>,
}

struct Running<Handle> {
    kind: RunningKind,
    key: Option<String>,
    input_id: Option<String>,
    handle: Option<Handle>,
    token: CancellationToken,
}

struct State<Handle> {
    closed: bool,
    /// Set by every actor outside the driver that can make a wake check due:
    /// the driver takes it, resets its failure count and checks.
    triggered: bool,
    /// The driver is deciding whether to run a wake turn.
    checking: bool,
    running: Option<Running<Handle>>,
    waiting: VecDeque<Item<Handle>>,
    held: Vec<Item<Handle>>,
    /// The last [`MAX_REMEMBERED_INPUTS`] finished inputs by input id.
    finished: VecDeque<(String, Handle)>,
}

impl<Handle: Clone> State<Handle> {
    fn is_busy(&self) -> bool {
        self.running.is_some() || self.checking || !self.waiting.is_empty() || !self.held.is_empty()
    }

    fn tracked(&self, input_id: &str) -> Option<Handle> {
        let queued = self
            .waiting
            .iter()
            .chain(self.held.iter())
            .find(|item| item.request.input_id.as_deref() == Some(input_id))
            .map(|item| item.request.handle.clone());
        queued
            .or_else(|| {
                self.running
                    .as_ref()
                    .filter(|running| running.input_id.as_deref() == Some(input_id))
                    .and_then(|running| running.handle.clone())
            })
            .or_else(|| {
                self.finished
                    .iter()
                    .find(|(id, _)| id == input_id)
                    .map(|(_, handle)| handle.clone())
            })
    }

    fn remember(&mut self, input_id: Option<String>, handle: Option<Handle>) {
        let (Some(input_id), Some(handle)) = (input_id, handle) else {
            return;
        };
        self.finished.retain(|(id, _)| *id != input_id);
        if self.finished.len() >= MAX_REMEMBERED_INPUTS {
            self.finished.pop_front();
        }
        self.finished.push_back((input_id, handle));
    }
}

struct Inner<H: TurnHost> {
    controller: Arc<Controller>,
    host: Arc<H>,
    state: Mutex<State<H::Handle>>,
    changes: watch::Sender<u64>,
    /// Wakes the driver after a state change from outside it.
    wake_driver: Notify,
    /// Cancelled by `close` and by the `stop` token given to `open`. Every
    /// running item's token is a child of it.
    shutdown: CancellationToken,
    stopped: watch::Sender<bool>,
}

impl<H: TurnHost> Inner<H> {
    fn lock(&self) -> MutexGuard<'_, State<H::Handle>> {
        self.state
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
    }

    /// Tells watchers and the host that the state changed. Call it without
    /// the lock.
    fn changed(&self) {
        self.changes.send_modify(|version| *version += 1);
        self.host.changed();
    }

    fn journal_error(&self, error: &MailboxError) -> JournalError {
        JournalError {
            message: self.controller.redact_error(&error.to_string()),
            commit_unknown: error.commit_unknown(),
        }
    }

    fn close(&self) {
        let discarded = {
            let mut state = self.lock();
            if state.closed {
                return;
            }
            state.closed = true;
            let mut discarded: Vec<H::Handle> = state
                .held
                .drain(..)
                .map(|item| item.request.handle)
                .collect();
            discarded.extend(state.waiting.drain(..).map(|item| item.request.handle));
            discarded
        };
        self.shutdown.cancel();
        self.wake_driver.notify_one();
        for handle in discarded {
            self.host.discarded(handle, Discard::Closed);
        }
        self.changed();
    }

    /// Takes the claim and returns the token it runs under.
    fn take_claim(
        &self,
        request: ClaimRequest<H::Handle>,
    ) -> Result<CancellationToken, ScheduleError<H::Handle>> {
        let mut state = self.lock();
        if state.closed || self.shutdown.is_cancelled() {
            return Err(ScheduleError::Closed);
        }
        if let Some(input_id) = &request.input_id {
            if let Some(handle) = state.tracked(input_id) {
                return Err(ScheduleError::Tracked(handle));
            }
            if self.controller.has_input(input_id) {
                return Err(ScheduleError::Delivered);
            }
        }
        if state.is_busy() {
            return Err(ScheduleError::Busy);
        }
        let token = self.shutdown.child_token();
        state.running = Some(Running {
            kind: match request.kind {
                ClaimKind::Turn => RunningKind::Turn,
                ClaimKind::Compaction => RunningKind::Compaction,
            },
            key: request.key,
            input_id: request.input_id,
            handle: request.handle,
            token: token.clone(),
        });
        Ok(token)
    }
}

/// The scheduler of one session. See the module documentation.
pub struct TurnScheduler<H: TurnHost> {
    inner: Arc<Inner<H>>,
}

impl<H: TurnHost> TurnScheduler<H> {
    /// Reads the inputs saved in the journal, holds them until the first wake
    /// check, and starts the driver task. `stop` ends the scheduler like
    /// [`Self::close`]. It must run inside a Tokio runtime.
    pub fn open(controller: Arc<Controller>, host: Arc<H>, stop: CancellationToken) -> Arc<Self> {
        let held: Vec<Item<H::Handle>> = controller
            .restorable_prompts()
            .into_iter()
            .map(|prompt| Item {
                request: QueueRequest {
                    key: prompt.input_id.clone(),
                    input_id: Some(prompt.input_id.clone()),
                    turn_id: (!prompt.turn_id.is_empty()).then(|| prompt.turn_id.clone()),
                    text: prompt.text.clone(),
                    image: None,
                    channel: prompt.channel,
                    origin: prompt.origin.clone(),
                    input_provenance: prompt.input_provenance,
                    handle: host.restored(&prompt),
                },
                saved: true,
                restored: Some(prompt),
            })
            .collect();
        let mailbox_updates = controller
            .notification_mailbox()
            .map(|mailbox| otto_assembly::mailbox_updates::updates(mailbox.as_ref()));
        let task_updates = controller.subagent_tasks().map(|tasks| tasks.updates());
        let inner = Arc::new(Inner {
            controller,
            host,
            state: Mutex::new(State {
                closed: false,
                triggered: false,
                checking: false,
                running: None,
                waiting: VecDeque::new(),
                held,
                finished: VecDeque::new(),
            }),
            changes: watch::channel(0).0,
            wake_driver: Notify::new(),
            shutdown: stop.child_token(),
            stopped: watch::channel(false).0,
        });
        tokio::spawn(driver::drive(
            Arc::clone(&inner),
            mailbox_updates,
            task_updates,
        ));
        inner.changed();
        Arc::new(Self { inner })
    }

    /// Queues an input, or starts it at once when nothing runs or waits.
    ///
    /// The checks run in this order: closed, an input id that is tracked,
    /// an input id the transcript holds, the limit of [`MAX_QUEUED`] waiting
    /// inputs (restored ones included), then idle. An idle scheduler takes
    /// the input without a journal write. Otherwise the input is saved and
    /// queued, with its provenance marked as queued.
    pub fn enqueue(
        &self,
        mut input: QueueRequest<H::Handle>,
    ) -> Result<Enqueued, ScheduleError<H::Handle>> {
        let inner = &self.inner;
        let mut state = inner.lock();
        if state.closed || inner.shutdown.is_cancelled() {
            return Err(ScheduleError::Closed);
        }
        if let Some(input_id) = &input.input_id {
            if let Some(handle) = state.tracked(input_id) {
                return Err(ScheduleError::Tracked(handle));
            }
            if inner.controller.has_input(input_id) {
                return Err(ScheduleError::Delivered);
            }
        }
        if state.waiting.len() + state.held.len() >= MAX_QUEUED {
            return Err(ScheduleError::QueueFull);
        }
        if !state.is_busy() {
            state.waiting.push_back(Item {
                request: input,
                saved: false,
                restored: None,
            });
            state.triggered = true;
            drop(state);
            inner.wake_driver.notify_one();
            inner.changed();
            return Ok(Enqueued::Started);
        }
        if let Some(provenance) = &mut input.input_provenance {
            provenance.delivery = InputDelivery::Queued;
        }
        let mut unknown = None;
        if let Some(journal) = inner.controller.turn_queue() {
            let saved = journal.save(&QueuedPrompt {
                input_id: input.key.clone(),
                turn_id: input.turn_id.clone().unwrap_or_default(),
                text: input.text.clone(),
                channel: input.channel,
                origin: input.origin.clone(),
                image_dropped: input.image.is_some(),
                input_provenance: input.input_provenance,
            });
            match saved {
                Ok(()) => {}
                Err(message) if message == PROMPT_COMMIT_UNKNOWN => {
                    unknown = Some(input.handle.clone());
                }
                Err(_) => return Err(ScheduleError::NotPersisted),
            }
        }
        let position = state.held.len() + state.waiting.len();
        state.waiting.push_back(Item {
            saved: true,
            request: input,
            restored: None,
        });
        drop(state);
        inner.wake_driver.notify_one();
        inner.changed();
        match unknown {
            Some(handle) => Err(ScheduleError::CommitUnknown(handle)),
            None => Ok(Enqueued::Waiting { position }),
        }
    }

    /// Claims the session for a turn or compaction the frontend runs itself.
    /// It fails with `Busy` when anything runs, waits or is restored. The
    /// claim ends when the returned guard is dropped.
    pub fn claim(
        &self,
        request: ClaimRequest<H::Handle>,
    ) -> Result<Claim<H>, ScheduleError<H::Handle>> {
        let kind = match request.kind {
            ClaimKind::Turn => RunningKind::Turn,
            ClaimKind::Compaction => RunningKind::Compaction,
        };
        let input_id = request.input_id.clone();
        let handle = request.handle.clone();
        let token = self.inner.take_claim(request)?;
        self.inner.changed();
        Ok(Claim {
            inner: Arc::clone(&self.inner),
            token,
            input_id,
            handle,
            kind,
        })
    }

    /// Waits until nothing runs, waits or is restored, then claims. It
    /// returns `Cancelled` when `cancel` fires and `Closed` when the
    /// scheduler closes first.
    pub async fn claim_when_idle(
        &self,
        request: ClaimRequest<H::Handle>,
        cancel: &CancellationToken,
    ) -> Result<Claim<H>, ScheduleError<H::Handle>> {
        let mut changes = self.inner.changes.subscribe();
        loop {
            if cancel.is_cancelled() {
                return Err(ScheduleError::Cancelled);
            }
            match self.claim(request.clone()) {
                Err(ScheduleError::Busy) => {}
                other => return other,
            }
            tokio::select! {
                () = cancel.cancelled() => return Err(ScheduleError::Cancelled),
                changed = changes.changed() => {
                    if changed.is_err() {
                        return Err(ScheduleError::Closed);
                    }
                }
            }
        }
    }

    /// Removes the waiting item `key`, or cancels it when it runs.
    ///
    /// A waiting item is removed from the journal first. When that fails the
    /// error is returned and nothing in memory changes. Then the item is
    /// removed and the host gets [`Discard::Cancelled`]. Returns the handle of
    /// the item that was removed or cancelled, or `None` when `key` is
    /// unknown.
    pub fn cancel_item(&self, key: &str) -> Result<Option<H::Handle>, JournalError> {
        let inner = &self.inner;
        let mut state = inner.lock();
        let waiting = state
            .waiting
            .iter()
            .position(|item| item.request.key == key);
        let held = state.held.iter().position(|item| item.request.key == key);
        if waiting.is_some() || held.is_some() {
            let saved = match (waiting, held) {
                (Some(index), _) => state.waiting[index].saved,
                (None, Some(index)) => state.held[index].saved,
                (None, None) => false,
            };
            if saved
                && let Some(journal) = inner.controller.turn_queue()
                && let Err(error) = journal.forget(key)
            {
                return Err(inner.journal_error(&error));
            }
            let item = match (waiting, held) {
                (Some(index), _) => state.waiting.remove(index),
                (None, Some(index)) => Some(state.held.remove(index)),
                (None, None) => None,
            };
            state.triggered = true;
            drop(state);
            inner.wake_driver.notify_one();
            let handle = item.map(|item| item.request.handle);
            if let Some(handle) = &handle {
                inner.host.discarded(handle.clone(), Discard::Cancelled);
            }
            inner.changed();
            return Ok(handle);
        }
        let running = state
            .running
            .as_ref()
            .filter(|running| running.key.as_deref() == Some(key));
        Ok(running.and_then(|running| {
            running.token.cancel();
            running.handle.clone()
        }))
    }

    /// Clears the journal, cancels what runs and discards every waiting and
    /// restored item with [`Discard::Cancelled`]. Returns how many it
    /// discarded. When the journal cannot be cleared only what runs is
    /// cancelled, the queue stays and the error is returned.
    ///
    /// This is the operation of a protocol that cannot say which item to
    /// cancel (ACP `session/cancel`). A caller that must leave everything as
    /// it was when the journal fails uses [`Self::cancel_all_or_nothing`].
    pub fn cancel_all(&self) -> Result<usize, JournalError> {
        self.cancel_all_inner(true)
    }

    /// Like [`Self::cancel_all`], except that the journal is cleared first
    /// and a failure changes nothing: what runs is not cancelled, the queue
    /// stays and the error is returned. A caller that answers the failure
    /// with an error (`DELETE /v1/sessions/{id}`) uses this, so the failed
    /// request has no side effect.
    pub fn cancel_all_or_nothing(&self) -> Result<usize, JournalError> {
        self.cancel_all_inner(false)
    }

    fn cancel_all_inner(&self, cancel_running_on_error: bool) -> Result<usize, JournalError> {
        let inner = &self.inner;
        let mut state = inner.lock();
        if let Some(journal) = inner.controller.turn_queue()
            && let Err(error) = journal.clear()
        {
            if cancel_running_on_error && let Some(running) = &state.running {
                running.token.cancel();
            }
            return Err(inner.journal_error(&error));
        }
        if let Some(running) = &state.running {
            running.token.cancel();
        }
        let mut discarded: Vec<H::Handle> = state
            .held
            .drain(..)
            .map(|item| item.request.handle)
            .collect();
        discarded.extend(state.waiting.drain(..).map(|item| item.request.handle));
        state.triggered = true;
        drop(state);
        inner.wake_driver.notify_one();
        let count = discarded.len();
        for handle in discarded {
            inner.host.discarded(handle, Discard::Cancelled);
        }
        inner.changed();
        Ok(count)
    }

    /// Refuses new inputs, cancels what runs, discards waiting and restored
    /// items with [`Discard::Closed`], and ends the driver. The journal is
    /// not touched, so the next open restores its inputs.
    pub fn close(&self) {
        self.inner.close();
    }

    pub fn snapshot(&self) -> Snapshot<H::Handle> {
        let state = self.inner.lock();
        Snapshot {
            running: state.running.as_ref().map(|running| RunningSnapshot {
                kind: running.kind,
                key: running.key.clone(),
                handle: running.handle.clone(),
            }),
            waiting: state
                .waiting
                .iter()
                .map(|item| item.request.handle.clone())
                .collect(),
            held: state
                .held
                .iter()
                .map(|item| item.request.handle.clone())
                .collect(),
            checking: state.checking,
            closed: state.closed,
        }
    }

    /// A counter that grows on every state change.
    pub fn changes(&self) -> watch::Receiver<u64> {
        self.inner.changes.subscribe()
    }

    /// Resolves when the driver task has ended.
    pub async fn stopped(&self) {
        let mut stopped = self.inner.stopped.subscribe();
        let _ = stopped.wait_for(|ended| *ended).await;
    }
}

impl<H: TurnHost> Drop for TurnScheduler<H> {
    fn drop(&mut self) {
        self.inner.close();
    }
}

/// A turn or compaction that a frontend runs itself. Dropping the guard ends
/// the claim, makes a wake check due and tells the host.
pub struct Claim<H: TurnHost> {
    inner: Arc<Inner<H>>,
    token: CancellationToken,
    input_id: Option<String>,
    handle: Option<H::Handle>,
    kind: RunningKind,
}

impl<H: TurnHost> Claim<H> {
    /// Cancelled by `cancel_item` with the claim's key, by `cancel_all` and by
    /// `close`.
    pub fn cancel_token(&self) -> &CancellationToken {
        &self.token
    }

    pub fn handle(&self) -> Option<&H::Handle> {
        self.handle.as_ref()
    }

    pub fn kind(&self) -> ClaimKind {
        match self.kind {
            RunningKind::Compaction => ClaimKind::Compaction,
            _ => ClaimKind::Turn,
        }
    }
}

impl<H: TurnHost> Drop for Claim<H> {
    fn drop(&mut self) {
        {
            let mut state = self.inner.lock();
            state.running = None;
            state.remember(self.input_id.take(), self.handle.take());
            state.triggered = true;
        }
        self.inner.wake_driver.notify_one();
        self.inner.changed();
    }
}
