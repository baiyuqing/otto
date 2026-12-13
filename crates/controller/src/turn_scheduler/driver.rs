//! The driver task of a [`super::TurnScheduler`]: runs queued inputs and wake
//! turns inline, one at a time, and retries failed wake checks.

use std::sync::Arc;
use std::time::Duration;

use otto_assembly::mailbox_updates::Updates;
use tokio::sync::watch;
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

use super::{Inner, Item, RunResult, Running, RunningKind, TurnHost};
use crate::turn_queue::QueuedPrompt;
use crate::{CLOSED, PROMPT_ACTIVE};

/// The delay of the next check after `prepare_wake` found the controller busy
/// with an operation that does not notify the scheduler.
const ACTIVE_RECHECK: Duration = Duration::from_secs(1);
/// The delays of the retries after successive wake failures. After the last
/// retry fails no timer remains until an external trigger.
const FAILURE_RETRIES: [Duration; 3] = [
    Duration::from_secs(5),
    Duration::from_secs(30),
    Duration::from_secs(120),
];

/// What only the driver task knows.
struct Local {
    /// A wake check is due.
    check_wake: bool,
    /// Wake failures since the last success or external trigger.
    failures: usize,
    retry_at: Option<Instant>,
}

impl Local {
    /// An event that makes a check due and clears the failure count: a
    /// mailbox or task update, a claim release, an item end, an enqueue.
    fn external(&mut self) {
        self.failures = 0;
        self.check_wake = true;
    }
}

enum Decision<Handle> {
    Stop,
    Idle,
    Run(Box<Item<Handle>>, CancellationToken),
    /// `first` is the check that releases the restored inputs.
    WakeCheck {
        first: bool,
    },
}

/// What one wake check came to.
enum Outcome {
    Nothing,
    Ran(RunResult),
    /// `prepare_wake` found the controller occupied.
    Occupied,
    Failed(String),
    Closed,
}

pub(super) async fn drive<H: TurnHost>(
    inner: Arc<Inner<H>>,
    mut mailbox_updates: Option<Updates>,
    mut task_updates: Option<watch::Receiver<u64>>,
) {
    let mut local = Local {
        check_wake: true,
        failures: 0,
        retry_at: None,
    };
    // The first check below covers whatever changed before the driver started.
    mark_seen(&mut mailbox_updates, &mut task_updates);
    loop {
        if inner.shutdown.is_cancelled() {
            inner.close();
            break;
        }
        match inner.decide(&mut local) {
            Decision::Stop => break,
            Decision::Run(item, token) => {
                inner.changed();
                inner.run_item(*item, token).await;
                local.external();
                continue;
            }
            Decision::WakeCheck { first } => {
                inner.wake_check(first, &mut local).await;
                continue;
            }
            Decision::Idle => {}
        }
        tokio::select! {
            () = inner.wake_driver.notified() => {}
            changed = mailbox_changed(&mut mailbox_updates) => {
                if changed {
                    local.external();
                    mark_seen(&mut mailbox_updates, &mut task_updates);
                }
            }
            changed = tasks_changed(&mut task_updates) => {
                if changed {
                    local.external();
                    mark_seen(&mut mailbox_updates, &mut task_updates);
                }
            }
            () = sleep_until(local.retry_at) => {
                local.retry_at = None;
                local.check_wake = true;
            }
            () = inner.shutdown.cancelled() => {}
        }
    }
    inner.stopped.send_replace(true);
}

/// One notification changes the mailbox and the task registry together. The
/// check that follows covers both signals, so neither fires a second check.
fn mark_seen(mailbox: &mut Option<Updates>, tasks: &mut Option<watch::Receiver<u64>>) {
    if let Some(updates) = mailbox {
        updates.borrow_and_update();
    }
    if let Some(updates) = tasks {
        updates.borrow_and_update();
    }
}

/// Resolves true on a mailbox update. After the mailbox closes it never
/// resolves again.
async fn mailbox_changed(updates: &mut Option<Updates>) -> bool {
    if let Some(receiver) = updates
        && receiver.changed().await.is_ok()
    {
        return true;
    }
    *updates = None;
    std::future::pending().await
}

/// Resolves true on a sub-agent task update. After the registry closes it
/// never resolves again.
async fn tasks_changed(updates: &mut Option<watch::Receiver<u64>>) -> bool {
    if let Some(receiver) = updates
        && receiver.changed().await.is_ok()
    {
        return true;
    }
    *updates = None;
    std::future::pending().await
}

async fn sleep_until(at: Option<Instant>) {
    match at {
        Some(at) => tokio::time::sleep_until(at).await,
        None => std::future::pending().await,
    }
}

impl<H: TurnHost> Inner<H> {
    /// Picks the next action in the order of the driver description: closed,
    /// occupied, the first wake check while inputs are restored, a waiting
    /// item, a due wake check.
    fn decide(&self, local: &mut Local) -> Decision<H::Handle> {
        let mut state = self.lock();
        if std::mem::take(&mut state.triggered) {
            local.external();
        }
        if state.closed {
            return Decision::Stop;
        }
        if state.running.is_some() || state.checking {
            return Decision::Idle;
        }
        if !state.held.is_empty() {
            state.checking = true;
            local.check_wake = false;
            return Decision::WakeCheck { first: true };
        }
        if let Some(item) = state.waiting.pop_front() {
            let token = self.shutdown.child_token();
            state.running = Some(Running {
                kind: RunningKind::Queued,
                key: Some(item.request.key.clone()),
                input_id: item.request.input_id.clone(),
                handle: Some(item.request.handle.clone()),
                token: token.clone(),
            });
            return Decision::Run(Box::new(item), token);
        }
        if local.check_wake {
            local.check_wake = false;
            state.checking = true;
            return Decision::WakeCheck { first: false };
        }
        Decision::Idle
    }

    async fn run_item(&self, item: Item<H::Handle>, token: CancellationToken) {
        let Item { request, saved, .. } = item;
        let key = request.key.clone();
        let input_id = request.input_id.clone();
        let handle = request.handle.clone();
        self.controller.set_next_input_id(Some(key.clone()));
        self.controller
            .set_next_input_provenance(request.input_provenance);
        // The result needs no handling: the item ends either way.
        let _ = self.host.run_queued(request, token).await;
        self.controller.set_next_input_id(None);
        {
            let mut state = self.lock();
            state.running = None;
            state.remember(input_id, Some(handle));
        }
        if saved && let Some(journal) = self.controller.turn_queue() {
            // A failed removal leaves the entry. The user message carries the
            // key by now, so a restart removes it without running it again.
            let _ = journal.forget(&key);
        }
        self.changed();
    }

    /// One wake check, then the retry policy for its outcome. The first check
    /// also releases the restored inputs, whatever its outcome.
    async fn wake_check(&self, first: bool, local: &mut Local) {
        local.retry_at = None;
        let outcome = self.try_wake().await;
        self.lock().checking = false;
        if first {
            self.release_restored();
        }
        match outcome {
            Outcome::Nothing => {}
            Outcome::Ran(RunResult::Completed) => local.external(),
            // A cancelled wake does not check again by itself: its
            // notifications are still pending and would start it again.
            Outcome::Ran(RunResult::Cancelled) => {}
            Outcome::Ran(RunResult::Error(message)) | Outcome::Failed(message) => {
                let message = self.controller.redact_error(&message);
                self.host.wake_failed(&message);
                local.failures += 1;
                local.retry_at = FAILURE_RETRIES
                    .get(local.failures - 1)
                    .map(|delay| Instant::now() + *delay);
            }
            Outcome::Occupied => local.retry_at = Some(Instant::now() + ACTIVE_RECHECK),
            Outcome::Closed => self.close(),
        }
        self.changed();
    }

    async fn try_wake(&self) -> Outcome {
        let pending = self
            .controller
            .notification_mailbox()
            .is_some_and(|mailbox| !mailbox.is_empty());
        if !pending {
            return Outcome::Nothing;
        }
        match self.controller.prepare_wake() {
            Ok(None) => Outcome::Nothing,
            Ok(Some(wake)) => {
                let token = self.shutdown.child_token();
                {
                    let mut state = self.lock();
                    if state.closed {
                        drop(state);
                        wake.cancel();
                        return Outcome::Closed;
                    }
                    state.checking = false;
                    state.running = Some(Running {
                        kind: RunningKind::Wake,
                        key: None,
                        input_id: None,
                        handle: None,
                        token: token.clone(),
                    });
                }
                self.changed();
                let result = self.host.run_wake(wake, token).await;
                self.lock().running = None;
                Outcome::Ran(result)
            }
            Err(message) if message == PROMPT_ACTIVE => Outcome::Occupied,
            Err(message) if message == CLOSED => Outcome::Closed,
            Err(message) => Outcome::Failed(message),
        }
    }

    /// Moves the restored items to the front of the queue in journal order
    /// and queues the restore notice before the first of them starts.
    fn release_restored(&self) {
        let prompts: Vec<QueuedPrompt> = {
            let mut state = self.lock();
            let held = std::mem::take(&mut state.held);
            let prompts = held
                .iter()
                .filter_map(|item| item.restored.clone())
                .collect();
            for item in held.into_iter().rev() {
                state.waiting.push_front(item);
            }
            prompts
        };
        self.controller.announce_restored_prompts(&prompts);
    }
}
